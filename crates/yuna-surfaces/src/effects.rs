//! What an input caused, written into a buffer the core owns and reuses
//! ([ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)).

use std::ops::Range;

use yuna_types::SurfaceId;

use crate::{Token, TransactionId, UpdateNumber};

/// What one input of [`Surfaces`](crate::Surfaces) caused. The core makes one, passes it to every
/// input and reads it after each: every input clears it first, so it always holds exactly what the
/// last input caused. Its lists keep their capacity, so that an input allocates nothing in a
/// steady state.
///
/// The displaced parts are values the core must release: it takes them with
/// [`Effects::drain_displaced`] before the next input, which would drop them.
#[derive(Debug)]
pub struct Effects<D> {
    /// Every batch's applies, one after the other; `batches` cuts them.
    pub(crate) applies: Vec<Apply>,
    pub(crate) batches: Vec<BatchRecord>,
    /// Every transaction's members applied and excluded, one after the other; `transactions`
    /// cuts them.
    pub(crate) members: Vec<SurfaceId>,
    pub(crate) transactions: Vec<DoneRecord>,
    pub(crate) tokens_dropped: Vec<Token>,
    pub(crate) displaced: Vec<D>,
    pub(crate) refusals: Vec<Refusal>,
}

/// A batch's place in the applies of its `Effects`.
#[derive(Debug, Clone)]
pub(crate) struct BatchRecord {
    pub(crate) applies: Range<usize>,
    pub(crate) transaction: Option<TransactionId>,
}

/// A transaction's places in the members of its `Effects`.
#[derive(Debug, Clone)]
pub(crate) struct DoneRecord {
    pub(crate) id: TransactionId,
    pub(crate) applied: Range<usize>,
    pub(crate) excluded: Range<usize>,
}

/// One surface applied: its waiting updates through `through` laid in order over its current
/// record. The core then tells the protocol modules that the surface applied through that number
/// ([`Buffered::apply_through`](crate::Buffered::apply_through)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Apply {
    /// The surface.
    pub surface: SurfaceId,
    /// The number of the last update applied.
    pub through: UpdateNumber,
}

/// Surfaces applied at once: one graph of content updates, or a transaction's members' graphs.
/// The core shows them in the same frame. A surface comes after every surface of the batch whose
/// updates depend on its own, a parent before its children; otherwise by increasing id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Batch<'a> {
    /// The transaction whose members this batch applies, if it is one's.
    pub transaction: Option<TransactionId>,
    /// The surfaces, in order, each once.
    pub applies: &'a [Apply],
}

/// A transaction finished, its members' graphs applied in its batch, if any applied. A member
/// that left before (destroyed, its client gone, or its tagged commit merged at the bound into an
/// untagged update or into a sync one, which drops the tag) is in neither list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransactionDone<'a> {
    /// The transaction.
    pub id: TransactionId,
    /// The members applied in its batch, in the order the core listed them.
    pub applied: &'a [SurfaceId],
    /// The members excluded: those late at its deadline, and those left out when it opened because
    /// they were late at an earlier one. The core draws them at their new place with their old
    /// content. In the order the core listed them.
    pub excluded: &'a [SurfaceId],
}

/// An object made inert past a bound
/// ([ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)):
/// it exists for its client and is never drawn. The store does not hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    /// The surface made inert.
    pub surface: SurfaceId,
    /// The bound it was past.
    pub bound: Bound,
}

/// A bound of the store's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// [`SURFACES_PER_CLIENT`](crate::SURFACES_PER_CLIENT).
    SurfacesPerClient,
    /// [`SUBSURFACES_PER_WINDOW`](crate::SUBSURFACES_PER_WINDOW).
    SubsurfacesPerWindow,
    /// [`SUBSURFACE_DEPTH`](crate::SUBSURFACE_DEPTH).
    SubsurfaceDepth,
}

impl<D> Effects<D> {
    /// An empty buffer.
    pub fn new() -> Self {
        Effects {
            applies: Vec::new(),
            batches: Vec::new(),
            members: Vec::new(),
            transactions: Vec::new(),
            tokens_dropped: Vec::new(),
            displaced: Vec::new(),
            refusals: Vec::new(),
        }
    }

    /// The batches applied, in the order they applied.
    pub fn batches(&self) -> impl ExactSizeIterator<Item = Batch<'_>> + '_ {
        self.batches.iter().map(|batch| Batch {
            transaction: batch.transaction,
            applies: self.applies.get(batch.applies.clone()).unwrap_or(&[]),
        })
    }

    /// The transactions finished, in the order they finished.
    pub fn transactions_done(&self) -> impl ExactSizeIterator<Item = TransactionDone<'_>> + '_ {
        self.transactions.iter().map(|done| TransactionDone {
            id: done.id,
            applied: self.members.get(done.applied.clone()).unwrap_or(&[]),
            excluded: self.members.get(done.excluded.clone()).unwrap_or(&[]),
        })
    }

    /// The tokens the crate dropped without their clearing: those of updates dropped with their
    /// surface or their client, and those a merge at the bound let go. The core closes what they
    /// stand for; it never hears of them again.
    pub fn tokens_dropped(&self) -> &[Token] {
        &self.tokens_dropped
    }

    /// What applies and merges displaced, and the records dropped whole.
    pub fn displaced(&self) -> &[D] {
        &self.displaced
    }

    /// Takes what applies and merges displaced, and the records dropped whole, for the core to
    /// release.
    pub fn drain_displaced(&mut self) -> std::vec::Drain<'_, D> {
        self.displaced.drain(..)
    }

    /// The objects made inert.
    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    /// Whether the input caused nothing.
    pub fn is_empty(&self) -> bool {
        self.applies.is_empty()
            && self.batches.is_empty()
            && self.transactions.is_empty()
            && self.tokens_dropped.is_empty()
            && self.displaced.is_empty()
            && self.refusals.is_empty()
    }

    /// Forgets the last input's effects, keeping the lists' capacity.
    pub(crate) fn clear(&mut self) {
        self.applies.clear();
        self.batches.clear();
        self.members.clear();
        self.transactions.clear();
        self.tokens_dropped.clear();
        self.displaced.clear();
        self.refusals.clear();
    }
}

impl<D> Default for Effects<D> {
    fn default() -> Self {
        Effects::new()
    }
}
