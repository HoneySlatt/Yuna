//! Yuna's queue of commits and the surfaces' store: what a client's commit becomes, what it waits
//! for, and when it applies, with no Wayland object
//! ([ADR-0161](../../../docs/adr/0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md)
//! to [ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md),
//! and [ADR-0167](../../../docs/adr/0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)
//! where the text is silent).
//!
//! This crate is level 1 of the crate map
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)):
//! it depends on `yuna-types` and `rustc-hash` alone, and no other crate of level 1.
//!
//! # The parts
//!
//! - [`Surfaces`]: wayland 1.26's content-update graph and the store of the core's record of each
//!   surface. The core tells it what clients and the event loop did, one input at a time: a
//!   surface made, a commit, a subsurface's parent or mode, a surface destroyed, a client gone, a
//!   constraint cleared, a transaction opened, the time passed. Each input writes what it caused
//!   into an [`Effects`] the core owns and reuses: the batches of applies, the transactions done,
//!   the tokens and the displaced parts of records it gives back, the objects made inert.
//! - [`SurfaceState`]: what the crate asks of the core's record, the type it stores.
//! - [`Buffered`]: a protocol module's double-buffered state of a surface, its copies numbered as
//!   the queue numbers commits.
//! - [`ClientQuotas`]: the counters of ADR-0164 that are not the graph's: a client's shared-memory
//!   pools and its windows not yet mapped.
//!
//! # What it promises
//!
//! - **The protocol's graph.** A commit makes a content update, sync or desync by whether the
//!   surface is effectively synchronised then; it depends on the update in front of it and on the
//!   last sync update of each direct child that no other update depends on yet. A desync update
//!   with no sync update in front of it is a candidate; when nothing in the graph it reaches is
//!   held, that whole graph applies, in one batch. A child's state set but not committed never
//!   applies with its parent. The tests compare the crate with a plain model of the text.
//! - **Constraints are the core's tokens** ([ADR-0163](../../../docs/adr/0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)):
//!   an update waits while it holds a token not cleared; the crate knows no fence, barrier or
//!   target. Every token a commit gives the crate is returned exactly once: cleared by the core,
//!   or dropped by the crate and listed in [`Effects::tokens_dropped`]. A token the crate never
//!   took (a commit on a surface it does not hold, a token it already holds) is not returned: the
//!   core still owns it.
//! - **The store gives back every record it drops.** Applying lays each update over the current
//!   record and returns what it displaced; a merge at the bound does the same; a surface destroyed
//!   returns its waiting updates, its pending and its current record, whole.
//! - **Transactions across windows**
//!   ([ADR-0165](../../../docs/adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md)):
//!   one in flight; its members apply in one batch when all are ready, or at its deadline those
//!   ready, the others excluded and left out of the next ones until they catch up.
//! - **No allocation in a steady state.** [`Effects`] is the caller's and keeps its capacity; the
//!   queues, the maps and the lists of each update are reused. A commit that nothing holds, on a
//!   surface not effectively synchronised, applies within the call with a constant number of
//!   lookups, plus one per direct child; a walk of the graph or of a tree is linear in what it
//!   visits: a walk up a tree in its depth, at most [`SUBSURFACE_DEPTH`]; the walk of the subtree
//!   that [`Surfaces::set_parent`] attaches, in its size, at most [`SUBSURFACES_PER_WINDOW`]
//!   surfaces below its top. A transaction's member is checked for readiness only when an input
//!   may have changed it ([`Surfaces::open_transaction`]); a client gone costs its own surfaces,
//!   never the store.
//!
//! # Its bounds
//!
//! The figures of ADR-0164 and ADR-0165, each a constant whose documentation says why:
//! [`QUEUE_PER_SURFACE`], [`SURFACES_PER_CLIENT`], [`SUBSURFACES_PER_WINDOW`],
//! [`SUBSURFACE_DEPTH`], [`POOLS_PER_CLIENT`], [`UNMAPPED_WINDOWS_PER_CLIENT`] and
//! [`TRANSACTION_TIMEOUT`]. ADR-0164's limits on a merged update's damage and frame callbacks are
//! the core's record's, kept by its [`SurfaceState::lay_over`]. Over a bound, the crate merges a
//! surface's newest waiting updates, or
//! makes the one object inert; it never asks the core to end a client
//! ([ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)).
//!
//! # Its failure behaviour
//!
//! Bad input never panics: a surface, a parent or a token the crate does not hold, a token given
//! twice, a time that goes back, a member listed twice. Each such call does nothing beyond what
//! its documentation says, and says so by its return value. The one panic is fatal by design: a
//! surface's update number, a `u64`, overflowing, which at a million commits a second takes
//! 584,000 years ([`Surfaces::commit`]).
//!
//! # What it never does
//!
//! It reads no clock and no descriptor: the core passes the time in, as a [`Duration`], and waits
//! on its own descriptors. It names no protocol's or module's type: it knows surfaces and clients
//! by Yuna's ids, and stores records whose type the core defines. It holds no `unsafe` code and no
//! global state.
//!
//! [`Duration`]: std::time::Duration

#![forbid(unsafe_code)]

mod bounds;
mod buffered;
mod commit;
mod effects;
mod quotas;
mod record;
mod surfaces;

pub use bounds::{
    POOLS_PER_CLIENT, QUEUE_PER_SURFACE, SUBSURFACE_DEPTH, SUBSURFACES_PER_WINDOW,
    SURFACES_PER_CLIENT, TRANSACTION_TIMEOUT, UNMAPPED_WINDOWS_PER_CLIENT,
};
pub use buffered::Buffered;
pub use commit::{Commit, Constraint, Token, TransactionId, UpdateNumber};
pub use effects::{Apply, Batch, Bound, Effects, Refusal, TransactionDone};
pub use quotas::{Admission, ClientQuotas, Quota};
pub use record::SurfaceState;
pub use surfaces::{Creation, ParentError, Surfaces};
