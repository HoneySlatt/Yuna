//! What a call of the scene caused, written into a buffer the caller owns and reuses
//! ([ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)'s
//! pattern).

use yuna_types::BufferId;

use crate::Inert;

/// What one call of [`Scene`](crate::Scene) caused. The caller makes one, passes it to every call
/// that takes it and reads it after each: each such call clears it first, so it holds exactly what
/// the last call caused. Its lists keep their capacity, so that a call allocates nothing for them
/// in a steady state.
#[derive(Debug, Default)]
pub struct Effects {
    pub(crate) released: Vec<BufferId>,
    pub(crate) inert: Vec<Inert>,
    pub(crate) list_full: bool,
}

impl Effects {
    /// An empty buffer.
    pub fn new() -> Effects {
        Effects::default()
    }

    /// The buffers whose last use the call ended, each once: the scene no longer reads them, and
    /// the core may give them back to their clients
    /// ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)'s
    /// release in two steps). A buffer set on an inert node is listed at once, unless the scene
    /// uses it elsewhere.
    pub fn released(&self) -> &[BufferId] {
        &self.released
    }

    /// The nodes the call made inert, past a bound.
    pub fn inert(&self) -> &[Inert] {
        &self.inert
    }

    /// Whether a latch filled its list to [`ENTRIES_PER_LIST`](crate::ENTRIES_PER_LIST) and left
    /// the bottom entries out. The walk stops there, so it does not count them.
    pub fn list_full(&self) -> bool {
        self.list_full
    }

    /// Whether the call caused nothing.
    pub fn is_empty(&self) -> bool {
        self.released.is_empty() && self.inert.is_empty() && !self.list_full
    }

    pub(crate) fn clear(&mut self) {
        self.released.clear();
        self.inert.clear();
        self.list_full = false;
    }
}
