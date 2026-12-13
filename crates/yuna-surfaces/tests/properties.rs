//! Property tests: random sequences of every input of `Surfaces`, over a few surfaces of two
//! clients with ids drawn from small ranges, so that trees, re-parenting, stale ids, held and
//! cleared tokens, transactions and their deadlines all occur.
//!
//! - `the_crate_behaves_as_the_texts_model`: a plain model of wayland 1.26's text, written below
//!   from the text alone, slow and obvious, runs the same inputs; after each, the crate's answers
//!   and effects equal the model's. The model does not merge at the bound: a commit that would
//!   fill a queue past it is skipped.
//! - `the_crate_behaves_as_the_texts_model_when_drops_cut_paths`: the same comparison on a family
//!   of sequences (`drops_sequence`) where a drop cuts the path from a desync update down to sync
//!   updates two levels below it, or leaves two queues each holding a sync update that only a
//!   desync update waiting behind the other's reaches, which random inputs rarely make.
//! - `the_bound_keeps_safety_and_liveness`: long sequences that flood queues past the bound,
//!   checked without the model.
//!
//! All three check, after every input, with a checker that tracks what the crate was told and
//! what it answered:
//!
//! - safety: each surface applies through increasing numbers, each one it gave and still waiting;
//!   an update committed while synchronised applies with an update of the parent it had then,
//!   unless a surface stopped being synchronised since or it merged at the bound into a desync
//!   one, whose kind the merged update keeps; a member's update held by a transaction
//!   applies only in that transaction's batch, and each member it lists as applied had its held
//!   updates applied there; no queue holds more than the bound, which the count of what each apply
//!   and merge displaced shows; every token is returned once, by a clear or a drop;
//! - liveness: at the end, once every token is cleared, every deadline passed and every surface
//!   has committed once more, deepest first, every queue is empty and every commit was applied or
//!   dropped exactly once, which the records' counts of commits show.
//!
//! A failure shrinks to the shortest sequence that still fails; proptest keeps its seed in
//! `properties.proptest-regressions`, which is committed so that the case runs again every time.

mod common;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use common::{Record, Released};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use yuna_surfaces::{
    Bound, Commit, Constraint, Creation, Effects, ParentError, QUEUE_PER_SURFACE, SUBSURFACE_DEPTH,
    SUBSURFACES_PER_WINDOW, SURFACES_PER_CLIENT, SurfaceState, Surfaces, TRANSACTION_TIMEOUT,
    Token, TransactionId,
};
use yuna_types::{ClientId, SurfaceId};

/// The surfaces' ids: 1 to `SURFACES`, and one more that is never made. Few, so that trees
/// three deep, re-parenting and a member's subsurfaces occur often.
const SURFACES: u64 = 4;
const CLIENTS: u64 = 2;
/// The updates a queue of the model may hold before an input's commit: one less than the bound,
/// so that the last round of commits, which gives every surface one more, never merges.
const OPS_ROOM: usize = QUEUE_PER_SURFACE - 1;

// ----- The inputs -----

#[derive(Debug, Clone)]
enum Op {
    Create {
        surface: u64,
        client: u64,
    },
    Attach {
        surface: u64,
    },
    Damage {
        surface: u64,
        rect: u32,
    },
    Commit(CommitOp),
    /// Commits many times, without constraints, to reach the bound.
    Flood {
        surface: u64,
        count: u32,
    },
    SetParent {
        child: u64,
        parent: Option<u64>,
    },
    SetSync {
        surface: u64,
        sync: bool,
    },
    Destroy {
        surface: u64,
    },
    ClientGone {
        client: u64,
    },
    Clear {
        pick: Pick,
        after: u64,
    },
    Open {
        members: Vec<u64>,
        after: u64,
    },
    Advance {
        after: u64,
    },
}

#[derive(Debug, Clone)]
struct CommitOp {
    surface: u64,
    constraints: Vec<Class>,
    tag: Tag,
    buffer: bool,
    after: u64,
}

#[derive(Debug, Clone, Copy)]
enum Class {
    Content,
    Order,
    Own,
}

#[derive(Debug, Clone, Copy)]
enum Tag {
    None,
    InFlight,
    Previous,
}

/// Which token a clear names.
#[derive(Debug, Clone, Copy)]
enum Pick {
    /// One given and not returned yet, by index.
    Held(usize),
    /// One returned already, by index.
    Returned(usize),
    /// One never given.
    Unknown,
}

fn surface_id(count: u64) -> impl Strategy<Value = u64> {
    prop_oneof![12 => 1..=count, 1 => Just(count + 1)]
}

fn after() -> impl Strategy<Value = u64> {
    prop_oneof![4 => Just(0u64), 4 => 1..=30u64, 1 => 150..=260u64]
}

fn class() -> impl Strategy<Value = Class> {
    prop_oneof![Just(Class::Content), Just(Class::Order), Just(Class::Own)]
}

fn tag() -> impl Strategy<Value = Tag> {
    prop_oneof![3 => Just(Tag::None), 3 => Just(Tag::InFlight), 1 => Just(Tag::Previous)]
}

fn pick() -> impl Strategy<Value = Pick> {
    prop_oneof![
        8 => any::<usize>().prop_map(Pick::Held),
        1 => any::<usize>().prop_map(Pick::Returned),
        1 => Just(Pick::Unknown),
    ]
}

fn commit_op(count: u64) -> impl Strategy<Value = CommitOp> {
    (
        surface_id(count),
        prop::collection::vec(class(), 0..=2),
        tag(),
        any::<bool>(),
        after(),
    )
        .prop_map(|(surface, constraints, tag, buffer, after)| CommitOp {
            surface,
            constraints,
            tag,
            buffer,
            after,
        })
}

/// A commit of `surface` without a tag, holding a token of each class listed.
fn commit_of(surface: u64, constraints: Vec<Class>) -> Op {
    Op::Commit(CommitOp {
        surface,
        constraints,
        tag: Tag::None,
        buffer: true,
        after: 0,
    })
}

/// A family of sequences where a drop cuts the path from a desync update down to sync updates two
/// levels below it, which random inputs rarely make: a chain of three surfaces (top, middle,
/// bottom) and a fourth, their ids shuffled; the bottom, the middle and the top commit in that
/// order, the top's update held, so that it reaches the others' sync updates; then some of the
/// tree's changes, in a random order, among them the middle moved under its former child, the
/// bottom, which can leave two queues each holding a sync update that only a desync update waiting
/// behind the other's reaches; then the top, or the middle, or the top's client is dropped, and
/// random inputs follow.
fn drops_sequence() -> impl Strategy<Value = Vec<Op>> {
    let ids = Just(vec![1u64, 2, 3, 4]).prop_shuffle();
    let clients = prop::collection::vec(1..=CLIENTS, SURFACES as usize);
    (ids, clients).prop_flat_map(|(ids, clients)| {
        let (top, middle, bottom, other) = (ids[0], ids[1], ids[2], ids[3]);
        let changes = vec![
            Op::SetParent {
                child: middle,
                parent: Some(bottom),
            },
            commit_of(bottom, Vec::new()),
            commit_of(middle, Vec::new()),
            commit_of(bottom, Vec::new()),
            Op::SetParent {
                child: bottom,
                parent: None,
            },
            Op::SetParent {
                child: middle,
                parent: None,
            },
            Op::SetParent {
                child: middle,
                parent: Some(other),
            },
            Op::SetParent {
                child: bottom,
                parent: Some(other),
            },
            Op::SetSync {
                surface: bottom,
                sync: false,
            },
            Op::SetSync {
                surface: middle,
                sync: false,
            },
            commit_of(middle, Vec::new()),
            commit_of(other, Vec::new()),
        ];
        let count = changes.len();
        // Each surface's client is the one at its place in `ids`: the top's is the first.
        let top_client = clients[0];
        let mut ops: Vec<Op> = ids
            .iter()
            .zip(&clients)
            .map(|(&surface, &client)| Op::Create { surface, client })
            .collect();
        ops.push(Op::SetParent {
            child: middle,
            parent: Some(top),
        });
        ops.push(Op::SetParent {
            child: bottom,
            parent: Some(middle),
        });
        (
            Just(ops),
            prop::collection::vec(class(), 0..=1),
            prop::collection::vec(class(), 0..=1),
            prop::sample::subsequence(changes, 1..=count).prop_shuffle(),
            prop_oneof![
                3 => Just(Op::Destroy { surface: top }),
                1 => Just(Op::Destroy { surface: middle }),
                1 => Just(Op::ClientGone { client: top_client }),
            ],
            prop::collection::vec(op(SURFACES, 1), 0..=10),
        )
            .prop_map(
                move |(mut ops, bottom_holds, middle_holds, changes, drop, rest)| {
                    ops.push(commit_of(bottom, bottom_holds));
                    ops.push(commit_of(middle, middle_holds));
                    ops.push(commit_of(top, vec![Class::Content]));
                    ops.extend(changes);
                    ops.push(drop);
                    ops.extend(rest);
                    ops
                },
            )
    })
}

/// Every input, over `count` surfaces; `flood` weighs the commits past the bound.
fn op(count: u64, flood: u32) -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (surface_id(count), 1..=CLIENTS)
            .prop_map(|(surface, client)| Op::Create { surface, client }),
        1 => surface_id(count).prop_map(|surface| Op::Attach { surface }),
        1 => (surface_id(count), 0..40u32).prop_map(|(surface, rect)| Op::Damage { surface, rect }),
        8 => commit_op(count).prop_map(Op::Commit),
        flood => (surface_id(count), 1..=40u32)
            .prop_map(|(surface, count)| Op::Flood { surface, count }),
        5 => (surface_id(count), prop::option::of(surface_id(count)))
            .prop_map(|(child, parent)| Op::SetParent { child, parent }),
        2 => (surface_id(count), any::<bool>())
            .prop_map(|(surface, sync)| Op::SetSync { surface, sync }),
        1 => surface_id(count).prop_map(|surface| Op::Destroy { surface }),
        1 => (1..=CLIENTS + 1).prop_map(|client| Op::ClientGone { client }),
        4 => (pick(), after()).prop_map(|(pick, after)| Op::Clear { pick, after }),
        2 => (prop::collection::vec(surface_id(count), 0..=4), after())
            .prop_map(|(members, after)| Op::Open { members, after }),
        1 => after().prop_map(|after| Op::Advance { after }),
    ]
}

// ----- The model of the text -----

/// A content update of the model, kept after it applies or drops so that indices stay.
#[derive(Debug, Clone)]
struct Cu {
    surface: u64,
    number: u64,
    /// A sync content update (SCU), or a desync one (DCU).
    sync: bool,
    /// Committed while synchronised, and its surface has not stopped being so since: it must
    /// apply with the update of its parent that depends on it. Once the surface stops, a former
    /// parent's update may reach it too, and the text applies it with whichever graph is free
    /// first.
    tied: bool,
    /// The children's SCUs it depends on; the CU in front of it is its queue's order.
    deps: Vec<usize>,
    tokens: BTreeSet<u64>,
    /// The transaction that held it, as a member's tagged update.
    held_by: Option<u64>,
    record: Option<Record>,
    waiting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    None,
    Waiting,
    LeftOut,
}

#[derive(Debug, Clone)]
struct ModelSurface {
    client: u64,
    parent: Option<u64>,
    children: Vec<u64>,
    sync_mode: bool,
    queue: Vec<usize>,
    next_number: u64,
    late: bool,
    member: Member,
    pending: Record,
    current: Record,
}

/// What one input of the model caused, as the crate's effects say it.
#[derive(Debug, Default)]
struct Out {
    batches: Vec<BatchSeen>,
    done: Vec<DoneSeen>,
    dropped: Vec<u64>,
    released: Vec<Released>,
    refusals: Vec<(u64, Bound)>,
    /// What the model found against its own safety properties.
    violations: Vec<String>,
}

type BatchSeen = (Option<u64>, Vec<(u64, u64)>);
type DoneSeen = (u64, Vec<u64>, Vec<u64>);

/// wayland 1.26's `wl_surface.commit` and `wl_subsurface` texts, ADR-0163's tokens and ADR-0165's
/// transactions, written as plainly as possible: every walk recomputed from scratch.
#[derive(Debug, Default)]
struct Model {
    surfaces: BTreeMap<u64, ModelSurface>,
    clients: BTreeMap<u64, usize>,
    cus: Vec<Cu>,
    tokens: BTreeMap<u64, usize>,
    /// The transaction in flight: its id, its deadline, its members.
    transaction: Option<(u64, Duration, Vec<u64>)>,
    transactions_opened: u64,
    /// The CUs that the CUs the input in progress dropped depended on, as they were when
    /// dropped, for the rule after a drop.
    dropped_deps: Vec<usize>,
    out: Out,
}

impl Model {
    fn in_flight(&self) -> Option<u64> {
        self.transaction.as_ref().map(|t| t.0)
    }

    /// "If a surface behaves as in synchronized mode, it is effectively synchronized": it has a
    /// parent, and its mode or its parent is.
    fn effectively_sync(&self, surface: u64) -> bool {
        let Some(s) = self.surfaces.get(&surface) else {
            return false;
        };
        match s.parent {
            None => false,
            Some(parent) => s.sync_mode || self.effectively_sync(parent),
        }
    }

    fn depth(&self, surface: u64) -> usize {
        let mut depth = 0;
        let mut at = surface;
        while let Some(parent) = self.surfaces.get(&at).and_then(|s| s.parent) {
            depth += 1;
            at = parent;
        }
        depth
    }

    fn descendants(&self, surface: u64) -> Vec<u64> {
        let mut found = Vec::new();
        let mut stack = self.surfaces[&surface].children.clone();
        while let Some(child) = stack.pop() {
            found.push(child);
            stack.extend(self.surfaces[&child].children.iter().copied());
        }
        found
    }

    fn queue_len(&self, surface: u64) -> usize {
        self.surfaces.get(&surface).map_or(0, |s| s.queue.len())
    }

    /// "the CU has a dependency on the CU in front of it".
    fn in_front(&self, cu: usize) -> Option<usize> {
        let queue = &self.surfaces.get(&self.cus[cu].surface)?.queue;
        let at = queue.iter().position(|&c| c == cu)?;
        at.checked_sub(1).map(|front| queue[front])
    }

    /// "the graph that's reachable by a candidate".
    fn graph(&self, start: usize) -> BTreeSet<usize> {
        let mut seen = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(cu) = stack.pop() {
            if !self.cus[cu].waiting || !seen.insert(cu) {
                continue;
            }
            stack.extend(self.in_front(cu));
            stack.extend(self.cus[cu].deps.iter().copied());
        }
        seen
    }

    /// An unsatisfied constraint: a token not cleared, or the transaction in flight's hold.
    fn constrained(&self, cu: usize, holds: bool) -> bool {
        let cu = &self.cus[cu];
        !cu.tokens.is_empty() || (holds && cu.held_by.is_some() && cu.held_by == self.in_flight())
    }

    /// "All DCUs which do not have a SCU in front of themselves in their queue, are candidates."
    fn candidates(&self, surface: u64) -> Vec<usize> {
        self.surfaces[&surface]
            .queue
            .iter()
            .copied()
            .take_while(|&cu| !self.cus[cu].sync)
            .collect()
    }

    /// The last candidate whose graph has no unsatisfied constraint.
    fn free_candidate(&self, surface: u64, holds: bool) -> Option<usize> {
        let mut free = None;
        for candidate in self.candidates(surface) {
            if self
                .graph(candidate)
                .iter()
                .any(|&cu| self.constrained(cu, holds))
            {
                break;
            }
            free = Some(candidate);
        }
        free
    }

    fn dependents(&self, cu: usize) -> Vec<usize> {
        (0..self.cus.len())
            .filter(|&d| self.cus[d].waiting && self.cus[d].deps.contains(&cu))
            .collect()
    }

    /// Whether a DCU reaches the CU. A DCU of the CU's own queue does not count: it waits behind
    /// the CU, no candidate while the CU waits, and could never apply it (the crate's reading,
    /// which agrees with the text until an update is dropped).
    fn reachable_by_a_dcu(&self, cu: usize) -> bool {
        (0..self.cus.len()).any(|d| {
            self.cus[d].waiting
                && !self.cus[d].sync
                && self.cus[d].surface != self.cus[cu].surface
                && self.graph(d).contains(&cu)
        })
    }

    /// "all SCUs in its queue which are not reachable by any DCU become DCUs and dependency edges
    /// from outside the queue to these CUs are removed".
    fn stop_being_sync(&mut self, surface: u64) {
        for &cu in &self.surfaces[&surface].queue {
            self.cus[cu].tied = false;
        }
        let end = self.surfaces[&surface].queue.len();
        self.convert_unreachable(surface, end);
    }

    /// The text's rule on the SCUs in front of index `end` of the surface's queue.
    fn convert_unreachable(&mut self, surface: u64, end: usize) {
        let unreachable: Vec<usize> = self.surfaces[&surface].queue[..end]
            .iter()
            .copied()
            .filter(|&cu| self.cus[cu].sync && !self.reachable_by_a_dcu(cu))
            .collect();
        self.turn_desync(surface, &unreachable);
    }

    /// The SCUs "become DCUs and dependency edges from outside the queue to these CUs are
    /// removed".
    fn turn_desync(&mut self, surface: u64, cus: &[usize]) {
        for &cu in cus {
            self.cus[cu].sync = false;
        }
        for d in 0..self.cus.len() {
            if self.cus[d].surface != surface {
                self.cus[d].deps.retain(|cu| !cus.contains(cu));
            }
        }
    }

    fn sync_of_all(&self) -> BTreeMap<u64, bool> {
        self.surfaces
            .keys()
            .map(|&s| (s, self.effectively_sync(s)))
            .collect()
    }

    /// The surfaces that stopped being synchronised follow the text's rule, a parent before its
    /// children: by depth, then id.
    fn follow_stops(&mut self, before: &BTreeMap<u64, bool>) {
        let mut stopped: Vec<(usize, u64)> = self
            .surfaces
            .keys()
            .copied()
            .filter(|s| before.get(s) == Some(&true) && !self.effectively_sync(*s))
            .map(|s| (self.depth(s), s))
            .collect();
        stopped.sort_unstable();
        for (_, surface) in stopped {
            self.stop_being_sync(surface);
        }
    }

    /// The crate's rule after a drop, stated as `yuna-surfaces`' `sync` module states it, in two
    /// steps. First, each surface follows the text's rule, by depth and then by id, on the SCUs no
    /// DCU reaches any more: all of them on an effectively desynchronised surface; on an
    /// effectively synchronised one, those in front of its last DCU, which no parent's commit can
    /// take. The crate finds the surfaces where that changes anything by walking down from the
    /// dropped updates; the model, plainly, runs the rule on every surface, which changes nothing
    /// on a surface whose SCUs a DCU still reaches. Then each of those SCUs that the dropped CUs
    /// reached (the graphs of the CUs they depended on) and that still cannot apply once every
    /// hold clears becomes a DCU, one at a time, by its surface's depth, then id, then its place
    /// in the queue. The comparison checks that the crate and the model agree.
    fn follow_drops(&mut self) {
        let dropped_deps = std::mem::take(&mut self.dropped_deps);
        let reached: BTreeSet<usize> = dropped_deps
            .iter()
            .flat_map(|&dep| self.graph(dep))
            .collect();
        let mut surfaces: Vec<(usize, u64)> =
            self.surfaces.keys().map(|&s| (self.depth(s), s)).collect();
        surfaces.sort_unstable();
        for &(_, surface) in &surfaces {
            let end = self.drop_rule_end(surface);
            self.convert_unreachable(surface, end);
        }
        for &(_, surface) in &surfaces {
            let end = self.drop_rule_end(surface);
            for at in 0..end {
                let cu = self.surfaces[&surface].queue[at];
                if self.cus[cu].sync && reached.contains(&cu) && !self.can_apply().contains(&cu) {
                    self.turn_desync(surface, &[cu]);
                }
            }
        }
    }

    /// The end, in the surface's queue, of the SCUs the rule after a drop covers.
    fn drop_rule_end(&self, surface: u64) -> usize {
        let queue = &self.surfaces[&surface].queue;
        if self.effectively_sync(surface) {
            queue
                .iter()
                .rposition(|&cu| !self.cus[cu].sync)
                .unwrap_or(0)
        } else {
            queue.len()
        }
    }

    /// The CUs that can apply once every hold clears, and no input comes: the graphs of the DCUs
    /// that can. A DCU can when every SCU in front of it in its queue is in the graph of a DCU
    /// that can: from the candidates, then from the DCUs their graphs free, until none is left.
    fn can_apply(&self) -> BTreeSet<usize> {
        let mut dcus = BTreeSet::new();
        let mut reached = BTreeSet::new();
        loop {
            let mut freed = Vec::new();
            for s in self.surfaces.values() {
                for (at, &cu) in s.queue.iter().enumerate() {
                    let in_front_can = s.queue[..at]
                        .iter()
                        .all(|front| !self.cus[*front].sync || reached.contains(front));
                    if !self.cus[cu].sync && !dcus.contains(&cu) && in_front_can {
                        freed.push(cu);
                    }
                }
            }
            if freed.is_empty() {
                return reached;
            }
            for cu in freed {
                dcus.insert(cu);
                reached.extend(self.graph(cu));
            }
        }
    }

    /// "the entire graph must be applied atomically": one batch, a surface after those whose CUs
    /// depend on its own, the smallest id first among those free to go.
    fn apply(&mut self, graph: &BTreeSet<usize>, transaction: Option<u64>) {
        for &cu in graph {
            if !self.cus[cu].sync || !self.cus[cu].tied {
                continue;
            }
            let parent = self.surfaces[&self.cus[cu].surface].parent;
            for d in self.dependents(cu) {
                if Some(self.cus[d].surface) == parent && !graph.contains(&d) {
                    self.out.violations.push(format!(
                        "sync update {} of {} applies without its parent's update {}",
                        self.cus[cu].number, self.cus[cu].surface, self.cus[d].number
                    ));
                }
            }
        }
        let mut by_surface: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
        for &cu in graph {
            by_surface.entry(self.cus[cu].surface).or_default().push(cu);
        }
        for (surface, cus) in &mut by_surface {
            let queue = &self.surfaces[surface].queue;
            cus.sort_by_key(|cu| queue.iter().position(|c| c == cu));
            if queue[..cus.len()] != cus[..] {
                self.out
                    .violations
                    .push(format!("a graph holds no prefix of {surface}'s queue"));
            }
        }
        let mut edges = BTreeSet::new();
        for &cu in graph {
            for &dep in &self.cus[cu].deps {
                let (from, to) = (self.cus[cu].surface, self.cus[dep].surface);
                if graph.contains(&dep) && from != to {
                    edges.insert((from, to));
                }
            }
        }
        let mut left: BTreeSet<u64> = by_surface.keys().copied().collect();
        let mut order = Vec::new();
        while let Some(&smallest) = left.iter().next() {
            let free = left.iter().copied().find(|&s| {
                !edges
                    .iter()
                    .any(|&(from, to)| to == s && left.contains(&from))
            });
            let next = free.unwrap_or(smallest);
            left.remove(&next);
            order.push(next);
        }
        let mut applies = Vec::new();
        for surface in order {
            let cus = &by_surface[&surface];
            let mut through = 0;
            for &cu in cus {
                let record = self.cus[cu].record.take().unwrap_or_default();
                let s = self
                    .surfaces
                    .get_mut(&surface)
                    .expect("a surface of the graph");
                self.out.released.push(s.current.lay_over(record));
                self.cus[cu].waiting = false;
                through = self.cus[cu].number;
            }
            let s = self
                .surfaces
                .get_mut(&surface)
                .expect("a surface of the graph");
            s.queue.drain(..cus.len());
            applies.push((surface, through));
        }
        self.out.batches.push((transaction, applies));
    }

    /// Applies every free graph, the smallest surface's first, until none is left.
    fn settle(&mut self) {
        while let Some(candidate) = self
            .surfaces
            .keys()
            .copied()
            .find_map(|s| self.free_candidate(s, true))
        {
            let graph = self.graph(candidate);
            self.apply(&graph, None);
        }
    }

    /// A member is ready when its newest tagged update is a candidate whose graph waits on nothing
    /// but the transaction.
    fn ready(&self, member: u64, id: u64) -> bool {
        let Some(s) = self.surfaces.get(&member) else {
            return false;
        };
        if s.member != Member::Waiting {
            return false;
        }
        let Some(at) = s
            .queue
            .iter()
            .rposition(|&cu| self.cus[cu].held_by == Some(id))
        else {
            return false;
        };
        if s.queue[..at].iter().any(|&cu| self.cus[cu].sync) {
            return false;
        }
        !self
            .graph(s.queue[at])
            .iter()
            .any(|&cu| self.constrained(cu, false))
    }

    fn waited_for(&self, member: u64) -> bool {
        self.surfaces
            .get(&member)
            .is_some_and(|s| s.member == Member::Waiting)
    }

    fn finish_if_ready(&mut self) {
        let Some((id, _, members)) = &self.transaction else {
            return;
        };
        if members
            .iter()
            .all(|&m| !self.waited_for(m) || self.ready(m, *id))
        {
            self.finish_transaction();
        }
    }

    fn finish_transaction(&mut self) {
        let Some((id, _, members)) = self.transaction.take() else {
            return;
        };
        let ready: Vec<u64> = members
            .iter()
            .copied()
            .filter(|&m| self.ready(m, id))
            .collect();
        let mut excluded = Vec::new();
        for &member in &members {
            let Some(s) = self.surfaces.get_mut(&member) else {
                continue;
            };
            match s.member {
                Member::Waiting if !ready.contains(&member) => {
                    s.late = true;
                    excluded.push(member);
                }
                Member::LeftOut => excluded.push(member),
                _ => {}
            }
            s.member = Member::None;
        }
        let mut union = BTreeSet::new();
        for &member in &ready {
            if let Some(candidate) = self.free_candidate(member, true) {
                union.extend(self.graph(candidate));
            }
        }
        if !union.is_empty() {
            self.apply(&union, Some(id));
        }
        self.out.done.push((id, ready, excluded));
        self.settle();
    }

    fn expire(&mut self, now: Duration) {
        if self
            .transaction
            .as_ref()
            .is_some_and(|&(_, deadline, _)| now >= deadline)
        {
            self.finish_transaction();
        }
    }

    /// Settles, then finishes the transaction if it is ready.
    fn after_input(&mut self) {
        self.settle();
        self.finish_if_ready();
    }

    fn create(&mut self, surface: u64, client: u64) -> Creation {
        self.out = Out::default();
        if self.surfaces.contains_key(&surface) {
            return Creation::Duplicate;
        }
        let stored = self.clients.entry(client).or_default();
        if *stored >= SURFACES_PER_CLIENT {
            self.out.refusals.push((surface, Bound::SurfacesPerClient));
            return Creation::Inert;
        }
        *stored += 1;
        self.surfaces.insert(
            surface,
            ModelSurface {
                client,
                parent: None,
                children: Vec::new(),
                sync_mode: true,
                queue: Vec::new(),
                next_number: 1,
                late: false,
                member: Member::None,
                pending: Record::default(),
                current: Record::default(),
            },
        );
        Creation::Stored
    }

    fn commit(
        &mut self,
        surface: u64,
        constraints: &[Constraint],
        tag: Option<u64>,
        now: Duration,
    ) -> Option<u64> {
        self.out = Out::default();
        self.expire(now);
        let sync = self.effectively_sync(surface);
        let in_flight = self.in_flight();
        let index = self.cus.len();
        let s = self.surfaces.get_mut(&surface)?;
        let number = s.next_number;
        s.next_number += 1;
        let record = Record::commit(&mut s.pending);
        let mut held_by = None;
        if !sync && let Some(tag) = tag {
            s.late = false;
            if Some(tag) == in_flight && s.member == Member::Waiting {
                held_by = Some(tag);
            }
        }
        let children = s.children.clone();
        let mut tokens = BTreeSet::new();
        for constraint in constraints {
            let token = constraint.token().0;
            if let Entry::Vacant(slot) = self.tokens.entry(token) {
                slot.insert(index);
                tokens.insert(token);
            }
        }
        // "the SCU at end of the queue of every direct child surface if that SCU exists and does
        // not have another dependent".
        let mut deps = Vec::new();
        for child in children {
            if let Some(&last) = self.surfaces[&child].queue.last()
                && self.cus[last].sync
                && self.dependents(last).is_empty()
            {
                deps.push(last);
            }
        }
        self.cus.push(Cu {
            surface,
            number,
            sync,
            tied: sync,
            deps,
            tokens,
            held_by,
            record: Some(record),
            waiting: true,
        });
        if let Some(s) = self.surfaces.get_mut(&surface) {
            s.queue.push(index);
        }
        self.after_input();
        Some(number)
    }

    fn cleared(&mut self, token: u64, now: Duration) -> bool {
        self.out = Out::default();
        self.expire(now);
        let Some(cu) = self.tokens.remove(&token) else {
            return false;
        };
        self.cus[cu].tokens.remove(&token);
        self.after_input();
        true
    }

    fn set_sync(&mut self, surface: u64, sync: bool) -> bool {
        self.out = Out::default();
        let before = self.sync_of_all();
        let Some(s) = self.surfaces.get_mut(&surface) else {
            return false;
        };
        s.sync_mode = sync;
        self.follow_stops(&before);
        self.after_input();
        true
    }

    fn set_parent(&mut self, child: u64, parent: Option<u64>) -> Result<(), ParentError> {
        self.out = Out::default();
        let Some(c) = self.surfaces.get(&child) else {
            return Err(ParentError::UnknownSurface);
        };
        let Some(parent) = parent else {
            if let Some(old) = c.parent {
                let before = self.sync_of_all();
                if let Some(p) = self.surfaces.get_mut(&old) {
                    p.children.retain(|&id| id != child);
                }
                if let Some(c) = self.surfaces.get_mut(&child) {
                    c.parent = None;
                }
                self.follow_stops(&before);
            }
            self.after_input();
            return Ok(());
        };
        if c.parent.is_some() {
            return Err(ParentError::AlreadyHasParent);
        }
        if !self.surfaces.contains_key(&parent) {
            return Err(ParentError::UnknownParent);
        }
        let mut at = Some(parent);
        while let Some(id) = at {
            if id == child {
                return Err(ParentError::Cycle);
            }
            at = self.surfaces[&id].parent;
        }
        let mut root = parent;
        while let Some(up) = self.surfaces[&root].parent {
            root = up;
        }
        let moved = 1 + self.descendants(child).len();
        let height = self
            .descendants(child)
            .iter()
            .map(|&d| self.depth(d) - self.depth(child))
            .max()
            .unwrap_or(0);
        let bound = if self.descendants(root).len() + moved > SUBSURFACES_PER_WINDOW {
            Some(Bound::SubsurfacesPerWindow)
        } else if self.depth(parent) + 1 + height > SUBSURFACE_DEPTH {
            Some(Bound::SubsurfaceDepth)
        } else {
            None
        };
        if let Some(bound) = bound {
            self.remove_surface(child);
            self.out.refusals.push((child, bound));
            self.follow_drops();
            self.after_input();
            return Ok(());
        }
        if let Some(c) = self.surfaces.get_mut(&child) {
            c.parent = Some(parent);
            c.sync_mode = true;
        }
        if let Some(p) = self.surfaces.get_mut(&parent) {
            p.children.push(child);
        }
        self.after_input();
        Ok(())
    }

    fn destroy(&mut self, surface: u64) -> bool {
        self.out = Out::default();
        if !self.surfaces.contains_key(&surface) {
            return false;
        }
        self.remove_surface(surface);
        self.follow_drops();
        self.after_input();
        true
    }

    fn client_gone(&mut self, client: u64) {
        self.out = Out::default();
        let gone: Vec<u64> = self
            .surfaces
            .iter()
            .filter(|(_, s)| s.client == client)
            .map(|(&id, _)| id)
            .collect();
        for surface in gone {
            self.remove_surface(surface);
        }
        self.clients.remove(&client);
        self.follow_drops();
        self.after_input();
    }

    /// Drops the surface's CUs, makes its children roots, and returns its records.
    fn remove_surface(&mut self, surface: u64) {
        let queue = std::mem::take(&mut self.surfaces.get_mut(&surface).expect("held").queue);
        for cu in queue {
            let tokens = std::mem::take(&mut self.cus[cu].tokens);
            for token in tokens {
                self.tokens.remove(&token);
                self.out.dropped.push(token);
            }
            let record = self.cus[cu].record.take().unwrap_or_default();
            self.out.released.push(Released::from(record));
            self.cus[cu].waiting = false;
            self.dropped_deps.extend(self.cus[cu].deps.iter().copied());
        }
        let before = self.sync_of_all();
        let children = std::mem::take(&mut self.surfaces.get_mut(&surface).expect("held").children);
        for child in &children {
            if let Some(c) = self.surfaces.get_mut(child) {
                c.parent = None;
            }
        }
        self.follow_stops(&before);
        let s = self.surfaces.remove(&surface).expect("held");
        if let Some(parent) = s.parent
            && let Some(p) = self.surfaces.get_mut(&parent)
        {
            p.children.retain(|&id| id != surface);
        }
        if let Some(stored) = self.clients.get_mut(&s.client) {
            *stored -= 1;
            if *stored == 0 {
                self.clients.remove(&s.client);
            }
        }
        self.out.released.push(Released::from(s.pending));
        self.out.released.push(Released::from(s.current));
    }

    fn open(&mut self, members: &[u64], now: Duration) -> Option<u64> {
        self.out = Out::default();
        self.expire(now);
        if self.transaction.is_some() {
            return None;
        }
        self.transactions_opened += 1;
        let id = self.transactions_opened;
        let mut listed = Vec::new();
        for &member in members {
            let Some(s) = self.surfaces.get_mut(&member) else {
                continue;
            };
            if s.member != Member::None {
                continue;
            }
            s.member = if s.late {
                Member::LeftOut
            } else {
                Member::Waiting
            };
            listed.push(member);
        }
        self.transaction = Some((id, now + TRANSACTION_TIMEOUT, listed));
        self.finish_if_ready();
        Some(id)
    }

    fn advance(&mut self, now: Duration) {
        self.out = Out::default();
        self.expire(now);
    }
}

// ----- The checker, which needs no model -----

/// An update the checker knows waits.
#[derive(Debug, Clone)]
struct Waiting {
    number: u64,
    /// Committed while synchronised under this parent, at this count of stops.
    sync_under: Option<(u64, u64)>,
    /// Held by this transaction, as a member's tagged update.
    held: Option<u64>,
}

#[derive(Debug, Clone)]
struct Live {
    client: u64,
    parent: Option<u64>,
    waiting: VecDeque<Waiting>,
    last_applied: u64,
}

#[derive(Debug, Clone)]
struct Tracked {
    id: u64,
    deadline: Duration,
    members: Vec<u64>,
    waited: BTreeSet<u64>,
    /// Members whose tagged commit merged into an update the checker cannot tell sync or desync
    /// (a surface stopped being synchronised since it was made): the merge kept or dropped the
    /// tag, so they may be listed, or superseded and in neither list.
    uncertain: BTreeSet<u64>,
}

/// What the crate was told and answered, and the properties it must keep.
#[derive(Debug, Default)]
struct Checker {
    next_token: u64,
    /// Tokens given with a commit the crate took, and not returned yet.
    outstanding: Vec<u64>,
    returned: Vec<u64>,
    live: BTreeMap<u64, Live>,
    /// How many times a surface may have stopped being synchronised: a sync update's tie to its
    /// parent is checked only while it has not changed.
    stops: u64,
    transaction: Option<Tracked>,
    previous: Option<u64>,
    late: BTreeSet<u64>,
    commits_made: u64,
    commits_dropped: u64,
    /// What the input in progress should displace: updates laid at applies and merges, and
    /// records dropped whole.
    expected_laid: usize,
    expected_dropped: usize,
}

impl Checker {
    fn fresh_token(&mut self) -> u64 {
        self.next_token += 1;
        self.next_token
    }

    fn returned(&mut self, token: u64) -> Result<(), TestCaseError> {
        let Some(at) = self.outstanding.iter().position(|&t| t == token) else {
            return Err(TestCaseError::fail(format!(
                "token {token} returned but not outstanding"
            )));
        };
        self.outstanding.remove(at);
        self.returned.push(token);
        Ok(())
    }

    /// A surface left the store: its waiting updates dropped, its children roots.
    fn removed(&mut self, surface: u64) {
        let Some(live) = self.live.remove(&surface) else {
            return;
        };
        self.expected_dropped += live.waiting.len() + 2;
        for other in self.live.values_mut() {
            if other.parent == Some(surface) {
                other.parent = None;
            }
        }
        self.stops += 1;
        self.late.remove(&surface);
        if let Some(t) = &mut self.transaction {
            t.waited.remove(&surface);
        }
    }

    fn depth(&self, surface: u64) -> usize {
        let mut depth = 0;
        let mut at = surface;
        while let Some(parent) = self.live.get(&at).and_then(|l| l.parent) {
            depth += 1;
            at = parent;
        }
        depth
    }

    /// A commit the crate took, `sync` saying whether the surface was effectively synchronised.
    fn committed(
        &mut self,
        surface: u64,
        number: u64,
        tag: Option<u64>,
        sync: bool,
    ) -> Result<(), TestCaseError> {
        self.commits_made += 1;
        let in_flight = self.transaction.as_ref().map(|t| t.id);
        let waited = self
            .transaction
            .as_ref()
            .is_some_and(|t| t.waited.contains(&surface));
        // A member made uncertain may have left the transaction: its later holds are not checked.
        let uncertain_member = self
            .transaction
            .as_ref()
            .is_some_and(|t| t.uncertain.contains(&surface));
        let stops = self.stops;
        let Some(live) = self.live.get_mut(&surface) else {
            return Ok(());
        };
        let mut held = None;
        if !sync && let Some(tag) = tag {
            self.late.remove(&surface);
            if Some(tag) == in_flight && waited && !uncertain_member {
                held = in_flight;
            }
        }
        let sync_under = if sync {
            live.parent.map(|parent| (parent, stops))
        } else {
            None
        };
        if live.waiting.len() < QUEUE_PER_SURFACE {
            live.waiting.push_back(Waiting {
                number,
                sync_under,
                held,
            });
            return Ok(());
        }
        // A full queue: the commit merges into the newest update waiting, which keeps its number,
        // its kind and so its tie to a parent, and takes the commit's hold, unless it stays sync
        // (ADR-0167). A sync update made since the last stop is sync still; a desync one never
        // becomes sync; one made before a stop may be either.
        let Some(newest) = live.waiting.back_mut() else {
            return Ok(());
        };
        prop_assert_eq!(number, newest.number, "a merged commit's number");
        let commit_held = held;
        let mut uncertain = false;
        match newest.sync_under {
            Some((_, made_at)) if made_at == stops => held = None,
            Some(_) if held.is_some() => {
                // Kept or dropped: not checked as held, still waited for, and allowed in neither
                // list.
                held = None;
                uncertain = true;
                if let Some(t) = &mut self.transaction {
                    t.uncertain.insert(surface);
                }
            }
            _ => {}
        }
        let older_held = std::mem::replace(&mut newest.held, held);
        self.expected_laid += 1;
        let still_held = live.waiting.iter().any(|w| w.held.is_some());
        if (older_held.is_some() || commit_held.is_some())
            && !still_held
            && !uncertain
            && let Some(t) = &mut self.transaction
        {
            t.waited.remove(&surface);
        }
        Ok(())
    }

    /// Checks what one input caused. `expiry` says that the input began with a transaction's
    /// deadline.
    fn observe(&mut self, effects: &Effects<Released>, expiry: bool) -> Result<(), TestCaseError> {
        for &token in effects.tokens_dropped() {
            self.returned(token.0)?;
        }
        let mut dones: Vec<DoneSeen> = effects
            .transactions_done()
            .map(|done| {
                (
                    done.id.0,
                    done.applied.iter().map(|s| s.0).collect(),
                    done.excluded.iter().map(|s| s.0).collect(),
                )
            })
            .collect();
        if expiry && let Some((id, _, excluded)) = dones.first() {
            // The deadline came first: the excluded members' held updates may apply alone in
            // this same input.
            for member in excluded {
                if let Some(live) = self.live.get_mut(member) {
                    for w in &mut live.waiting {
                        if w.held == Some(*id) {
                            w.held = None;
                        }
                    }
                }
            }
        }
        for batch in effects.batches() {
            let surfaces: BTreeSet<u64> = batch.applies.iter().map(|a| a.surface.0).collect();
            for apply in batch.applies {
                let (surface, through) = (apply.surface.0, apply.through.0);
                let Some(live) = self.live.get_mut(&surface) else {
                    return Err(TestCaseError::fail(format!("{surface} applied, not held")));
                };
                prop_assert!(
                    through > live.last_applied,
                    "{surface} applied through {through} after {}",
                    live.last_applied
                );
                live.last_applied = through;
                let mut last = None;
                while live.waiting.front().is_some_and(|w| w.number <= through) {
                    let Some(w) = live.waiting.pop_front() else {
                        break;
                    };
                    self.expected_laid += 1;
                    if let Some((parent, stops)) = w.sync_under {
                        prop_assert!(
                            stops != self.stops || surfaces.contains(&parent),
                            "{surface}'s sync update {} applied without its parent {parent}",
                            w.number
                        );
                    }
                    if let Some(id) = w.held {
                        prop_assert_eq!(
                            batch.transaction.map(|t| t.0),
                            Some(id),
                            "{}'s update {} held by transaction {} applied outside it",
                            surface,
                            w.number,
                            id
                        );
                    }
                    last = Some(w.number);
                }
                prop_assert_eq!(
                    last,
                    Some(through),
                    "{} applied a number not waiting",
                    surface
                );
            }
            if let Some(id) = batch.transaction
                && let Some(at) = dones.iter().position(|d| d.0 == id.0)
            {
                let done = dones.remove(at);
                self.done(&done)?;
            }
        }
        for done in dones {
            self.done(&done)?;
        }
        let laid = effects
            .displaced()
            .iter()
            .filter(|r| matches!(r, Released::Displaced(_)))
            .count();
        let mut dropped = 0;
        for released in effects.displaced() {
            if let Released::Dropped { commits, .. } = released {
                dropped += 1;
                self.commits_dropped += commits;
            }
        }
        prop_assert_eq!(
            laid,
            self.expected_laid,
            "updates laid at applies and merges"
        );
        prop_assert_eq!(dropped, self.expected_dropped, "records dropped whole");
        self.expected_laid = 0;
        self.expected_dropped = 0;
        Ok(())
    }

    /// A transaction done: its members, and the end of its hold.
    fn done(&mut self, &(id, ref applied, ref excluded): &DoneSeen) -> Result<(), TestCaseError> {
        let Some(t) = self.transaction.take() else {
            return Err(TestCaseError::fail(format!(
                "transaction {id} done, none open"
            )));
        };
        prop_assert_eq!(t.id, id);
        for member in applied {
            prop_assert!(
                t.waited.contains(member),
                "{member} applied, not waited for"
            );
            prop_assert!(!excluded.contains(member));
            let still_held = self
                .live
                .get(member)
                .is_some_and(|l| l.waiting.iter().any(|w| w.held == Some(id)));
            prop_assert!(
                !still_held,
                "{member} listed applied, its held update waits"
            );
        }
        for member in excluded {
            prop_assert!(
                t.members.contains(member),
                "{member} excluded, not a member"
            );
            // Late at the deadline: waited for and not ready. A member left out when the
            // transaction opened keeps its lateness, which a tagged commit since has cleared.
            if t.waited.contains(member) {
                self.late.insert(*member);
            }
        }
        for member in t.waited.difference(&t.uncertain) {
            prop_assert!(
                applied.contains(member) || excluded.contains(member),
                "{member} waited for, in neither list"
            );
        }
        for live in self.live.values_mut() {
            for w in &mut live.waiting {
                if w.held == Some(id) {
                    w.held = None;
                }
            }
        }
        self.previous = Some(id);
        Ok(())
    }
}

// ----- A run: the crate, the checker, and the model if any -----

struct Run {
    surfaces: Surfaces<Record>,
    effects: Effects<Released>,
    checker: Checker,
    model: Option<Model>,
    now: Duration,
    next_buffer: u64,
}

impl Run {
    fn new(with_model: bool) -> Self {
        Run {
            surfaces: Surfaces::new(),
            effects: Effects::new(),
            checker: Checker::default(),
            model: with_model.then(Model::default),
            now: Duration::ZERO,
            next_buffer: 0,
        }
    }

    /// Compares the crate's last effects with the model's, and the records and syncs of every
    /// surface.
    fn compare(&mut self) -> Result<(), TestCaseError> {
        let Some(model) = &self.model else {
            return Ok(());
        };
        prop_assert!(
            model.out.violations.is_empty(),
            "model: {:?}",
            model.out.violations
        );
        let batches: Vec<BatchSeen> = self
            .effects
            .batches()
            .map(|b| {
                (
                    b.transaction.map(|t| t.0),
                    b.applies
                        .iter()
                        .map(|a| (a.surface.0, a.through.0))
                        .collect(),
                )
            })
            .collect();
        prop_assert_eq!(&batches, &model.out.batches, "batches");
        let done: Vec<DoneSeen> = self
            .effects
            .transactions_done()
            .map(|d| {
                (
                    d.id.0,
                    d.applied.iter().map(|s| s.0).collect(),
                    d.excluded.iter().map(|s| s.0).collect(),
                )
            })
            .collect();
        prop_assert_eq!(&done, &model.out.done, "transactions done");
        let mut dropped: Vec<u64> = self.effects.tokens_dropped().iter().map(|t| t.0).collect();
        dropped.sort_unstable();
        let mut expected = model.out.dropped.clone();
        expected.sort_unstable();
        prop_assert_eq!(dropped, expected, "tokens dropped");
        prop_assert_eq!(
            self.effects.displaced(),
            &model.out.released[..],
            "displaced"
        );
        let refusals: Vec<(u64, Bound)> = self
            .effects
            .refusals()
            .iter()
            .map(|r| (r.surface.0, r.bound))
            .collect();
        prop_assert_eq!(&refusals, &model.out.refusals, "refusals");
        prop_assert_eq!(
            self.surfaces.next_deadline(),
            model.transaction.as_ref().map(|t| t.1)
        );
        for id in 1..=SURFACES + 1 {
            let surface = SurfaceId(id);
            prop_assert_eq!(
                self.surfaces.current(surface),
                model.surfaces.get(&id).map(|s| &s.current),
                "{}'s current record",
                id
            );
            prop_assert_eq!(
                self.surfaces.pending_mut(surface).cloned(),
                model.surfaces.get(&id).map(|s| s.pending.clone()),
                "{}'s pending record",
                id
            );
            prop_assert_eq!(
                self.surfaces.is_effectively_sync(surface),
                model.effectively_sync(id),
                "{}'s sync",
                id
            );
            if let Some(s) = model.surfaces.get(&id) {
                prop_assert!(s.queue.len() <= QUEUE_PER_SURFACE);
                prop_assert!(model.depth(id) <= SUBSURFACE_DEPTH);
                prop_assert!(model.descendants(id).len() <= SUBSURFACES_PER_WINDOW);
            }
        }
        Ok(())
    }

    /// Lets the time pass by `after`; a deadline passed is handled as its own input first, so
    /// that the checker sees each transaction's end in the input that causes it.
    fn pass(&mut self, after: u64) -> Result<(), TestCaseError> {
        self.now += Duration::from_millis(after);
        if self
            .checker
            .transaction
            .as_ref()
            .is_some_and(|t| self.now >= t.deadline)
        {
            self.advance()?;
        }
        Ok(())
    }

    fn advance(&mut self) -> Result<(), TestCaseError> {
        let expiry = self
            .checker
            .transaction
            .as_ref()
            .is_some_and(|t| self.now >= t.deadline);
        self.surfaces.advance(self.now, &mut self.effects);
        if let Some(model) = &mut self.model {
            model.advance(self.now);
        }
        self.checker.observe(&self.effects, expiry)?;
        self.compare()
    }

    fn attach(&mut self, surface: u64) {
        self.next_buffer += 1;
        let buffer = Some(self.next_buffer);
        if let Some(record) = self.surfaces.pending_mut(SurfaceId(surface)) {
            record.buffer = buffer;
        }
        if let Some(s) = self
            .model
            .as_mut()
            .and_then(|m| m.surfaces.get_mut(&surface))
        {
            s.pending.buffer = buffer;
        }
    }

    /// Commits, unless the model's queue holds `room` updates already: the model does not merge,
    /// so its queues stay under the bound.
    fn commit(&mut self, op: &CommitOp, room: usize) -> Result<(), TestCaseError> {
        if self
            .model
            .as_ref()
            .is_some_and(|m| m.queue_len(op.surface) >= room)
        {
            return Ok(());
        }
        self.pass(op.after)?;
        if op.buffer {
            self.attach(op.surface);
        }
        let constraints: Vec<Constraint> = op
            .constraints
            .iter()
            .map(|class| {
                let token = Token(self.checker.fresh_token());
                match class {
                    Class::Content => Constraint::Content(token),
                    Class::Order => Constraint::Order(token),
                    Class::Own => Constraint::Own(token),
                }
            })
            .collect();
        let tag = match op.tag {
            Tag::None => None,
            Tag::InFlight => self.checker.transaction.as_ref().map(|t| t.id),
            Tag::Previous => self.checker.previous,
        };
        let sync = self.surfaces.is_effectively_sync(SurfaceId(op.surface));
        let number = self.surfaces.commit(
            SurfaceId(op.surface),
            Commit {
                constraints: &constraints,
                transaction: tag.map(TransactionId),
            },
            self.now,
            &mut self.effects,
        );
        if let Some(model) = &mut self.model {
            prop_assert_eq!(
                number.map(|n| n.0),
                model.commit(op.surface, &constraints, tag, self.now),
                "commit's number"
            );
        }
        if let Some(number) = number {
            for constraint in &constraints {
                self.checker.outstanding.push(constraint.token().0);
            }
            self.checker.committed(op.surface, number.0, tag, sync)?;
        }
        self.checker.observe(&self.effects, false)?;
        self.compare()
    }

    fn apply(&mut self, op: &Op) -> Result<(), TestCaseError> {
        match op {
            &Op::Create { surface, client } => {
                let created =
                    self.surfaces
                        .create(SurfaceId(surface), ClientId(client), &mut self.effects);
                if let Some(model) = &mut self.model {
                    prop_assert_eq!(created, model.create(surface, client));
                }
                if created == Creation::Stored {
                    self.checker.live.insert(
                        surface,
                        Live {
                            client,
                            parent: None,
                            waiting: VecDeque::new(),
                            last_applied: 0,
                        },
                    );
                }
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::Attach { surface } => self.attach(surface),
            &Op::Damage { surface, rect } => {
                if let Some(record) = self.surfaces.pending_mut(SurfaceId(surface)) {
                    record.damage.push(rect);
                }
                if let Some(s) = self
                    .model
                    .as_mut()
                    .and_then(|m| m.surfaces.get_mut(&surface))
                {
                    s.pending.damage.push(rect);
                }
            }
            Op::Commit(commit) => self.commit(commit, OPS_ROOM)?,
            &Op::Flood { surface, count } => {
                for _ in 0..count {
                    self.commit(
                        &CommitOp {
                            surface,
                            constraints: Vec::new(),
                            tag: Tag::None,
                            buffer: true,
                            after: 0,
                        },
                        OPS_ROOM,
                    )?;
                }
            }
            &Op::SetParent { child, parent } => {
                let result = self.surfaces.set_parent(
                    SurfaceId(child),
                    parent.map(SurfaceId),
                    &mut self.effects,
                );
                if let Some(model) = &mut self.model {
                    prop_assert_eq!(result, model.set_parent(child, parent));
                }
                let inert = self.effects.refusals().iter().any(|r| r.surface.0 == child);
                if inert {
                    self.checker.removed(child);
                } else if result.is_ok() {
                    if parent.is_none() {
                        self.checker.stops += 1;
                    }
                    if let Some(live) = self.checker.live.get_mut(&child) {
                        live.parent = parent;
                    }
                }
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::SetSync { surface, sync } => {
                let held = self
                    .surfaces
                    .set_sync(SurfaceId(surface), sync, &mut self.effects);
                if let Some(model) = &mut self.model {
                    prop_assert_eq!(held, model.set_sync(surface, sync));
                }
                if !sync {
                    self.checker.stops += 1;
                }
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::Destroy { surface } => {
                let held = self.surfaces.destroy(SurfaceId(surface), &mut self.effects);
                if let Some(model) = &mut self.model {
                    prop_assert_eq!(held, model.destroy(surface));
                }
                prop_assert_eq!(held, self.checker.live.contains_key(&surface));
                self.checker.removed(surface);
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::ClientGone { client } => {
                self.surfaces
                    .client_gone(ClientId(client), &mut self.effects);
                if let Some(model) = &mut self.model {
                    model.client_gone(client);
                }
                let gone: Vec<u64> = self
                    .checker
                    .live
                    .iter()
                    .filter(|(_, l)| l.client == client)
                    .map(|(&id, _)| id)
                    .collect();
                for surface in gone {
                    self.checker.removed(surface);
                }
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::Clear { pick, after } => {
                self.pass(after)?;
                let token = match pick {
                    Pick::Held(at) if !self.checker.outstanding.is_empty() => {
                        self.checker.outstanding[at % self.checker.outstanding.len()]
                    }
                    Pick::Returned(at) if !self.checker.returned.is_empty() => {
                        self.checker.returned[at % self.checker.returned.len()]
                    }
                    _ => u64::MAX,
                };
                self.clear(token)?;
            }
            Op::Open { members, after } => {
                self.pass(*after)?;
                let ids: Vec<SurfaceId> = members.iter().map(|&m| SurfaceId(m)).collect();
                let opened = self
                    .surfaces
                    .open_transaction(&ids, self.now, &mut self.effects);
                if let Some(model) = &mut self.model {
                    prop_assert_eq!(opened.map(|t| t.0), model.open(members, self.now));
                }
                prop_assert_eq!(opened.is_some(), self.checker.transaction.is_none());
                if let Some(id) = opened {
                    let mut listed = Vec::new();
                    for &member in members {
                        if self.checker.live.contains_key(&member) && !listed.contains(&member) {
                            listed.push(member);
                        }
                    }
                    let waited = listed
                        .iter()
                        .copied()
                        .filter(|m| !self.checker.late.contains(m))
                        .collect();
                    self.checker.transaction = Some(Tracked {
                        id: id.0,
                        deadline: self.now + TRANSACTION_TIMEOUT,
                        members: listed,
                        waited,
                        uncertain: BTreeSet::new(),
                    });
                }
                self.checker.observe(&self.effects, false)?;
                self.compare()?;
            }
            &Op::Advance { after } => {
                self.now += Duration::from_millis(after);
                self.advance()?;
            }
        }
        Ok(())
    }

    fn clear(&mut self, token: u64) -> Result<(), TestCaseError> {
        let held = self
            .surfaces
            .cleared(Token(token), self.now, &mut self.effects);
        if let Some(model) = &mut self.model {
            prop_assert_eq!(held, model.cleared(token, self.now), "cleared {}", token);
        }
        prop_assert_eq!(
            held,
            self.checker.outstanding.contains(&token),
            "cleared {} answers whether it was held",
            token
        );
        if held {
            self.checker.returned(token)?;
        }
        self.checker.observe(&self.effects, false)?;
        self.compare()
    }

    /// Liveness: every token cleared, every deadline passed, every surface committed once more,
    /// deepest first; then nothing waits, and every commit was applied or dropped once.
    fn drain(&mut self) -> Result<(), TestCaseError> {
        self.now += Duration::from_secs(10);
        self.advance()?;
        while let Some(&token) = self.checker.outstanding.first() {
            self.clear(token)?;
        }
        let mut surfaces: Vec<(usize, u64)> = self
            .checker
            .live
            .keys()
            .map(|&s| (self.checker.depth(s), s))
            .collect();
        surfaces.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, surface) in surfaces {
            self.commit(
                &CommitOp {
                    surface,
                    constraints: Vec::new(),
                    tag: Tag::None,
                    buffer: false,
                    after: 0,
                },
                QUEUE_PER_SURFACE,
            )?;
        }
        for (surface, live) in &self.checker.live {
            prop_assert!(
                live.waiting.is_empty(),
                "{} still waits: {:?}",
                surface,
                live.waiting
            );
        }
        prop_assert!(self.checker.outstanding.is_empty());
        let applied: u64 = self
            .checker
            .live
            .keys()
            .filter_map(|&s| self.surfaces.current(SurfaceId(s)))
            .map(|r| r.commits)
            .sum();
        prop_assert_eq!(
            self.checker.commits_made,
            applied + self.checker.commits_dropped,
            "every commit applied or dropped exactly once"
        );
        Ok(())
    }
}

fn run(ops: &[Op], with_model: bool) -> Result<(), TestCaseError> {
    let mut run = Run::new(with_model);
    for op in ops {
        run.apply(op)?;
    }
    run.drain()
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1024,
        ..ProptestConfig::default()
    })]

    #[test]
    fn the_crate_behaves_as_the_texts_model(
        ops in prop::collection::vec(op(SURFACES, 1), 1..100),
    ) {
        run(&ops, true)?;
    }

    #[test]
    fn the_crate_behaves_as_the_texts_model_when_drops_cut_paths(ops in drops_sequence()) {
        run(&ops, true)?;
    }

    #[test]
    fn the_bound_keeps_safety_and_liveness(
        ops in prop::collection::vec(op(3, 3), 1..120),
    ) {
        run(&ops, false)?;
    }
}
