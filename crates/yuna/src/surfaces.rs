//! The boundary between the protocol modules and the surfaces
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
//!
//! A protocol module of Yuna's own keeps its state of each surface in a record of its own, by
//! surface, never in Smithay's surface data. Its double-buffered state is a [`DoubleBuffered`]:
//! requests write it pending; when Smithay applies the surface's state, Yuna's commit handling
//! (`state.rs`) tells each module, which makes pending current. While Yuna adds no blocker, that
//! apply runs within the commit request that makes it, the surface's own or, for a synchronised
//! subsurface, its parent's, and the state applied is what is pending then: what Smithay's own
//! cached state applies. When the surface is destroyed, each module drops its record.
//!
//! The modules on it: colour management (`colour/`) and the X11 shell (`xwayland/shell.rs`).
//! This type stays here until M2.16 wires the queue's crate, `yuna-surfaces`, whose `Buffered`
//! keeps a commit's state as numbered copies while it waits; the modules then take that type,
//! whichever of Smithay's store and Yuna's the switch of M2.16 picks
//! ([ADR-0162](../../../docs/adr/0162-yuna-surfaces-stores-the-cores-record-the-modules-keep-their-copies.md)).

/// A surface's state of one module: pending while requests write it, current once Smithay
/// applies the surface's state. Pending stays as it was after an apply, as the protocols ask of
/// their double-buffered state.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct DoubleBuffered<T> {
    pending: T,
    current: T,
}

impl<T: Clone> DoubleBuffered<T> {
    /// What requests have set since the last apply, or before.
    pub(crate) fn pending_mut(&mut self) -> &mut T {
        &mut self.pending
    }

    /// What the last apply made current.
    pub(crate) fn current(&self) -> &T {
        &self.current
    }

    /// The surface's state applied: pending becomes current.
    pub(crate) fn apply(&mut self) {
        self.current.clone_from(&self.pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_shows_only_once_applied_and_stays_pending() {
        let mut state: DoubleBuffered<Option<u32>> = DoubleBuffered::default();
        *state.pending_mut() = Some(3);
        assert_eq!(state.current(), &None);
        state.apply();
        assert_eq!(state.current(), &Some(3));
        // A later apply with nothing new keeps it.
        state.apply();
        assert_eq!(state.current(), &Some(3));
        *state.pending_mut() = None;
        state.apply();
        assert_eq!(state.current(), &None);
    }
}
