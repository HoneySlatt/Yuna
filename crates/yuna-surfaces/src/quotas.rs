//! The counters of ADR-0164 that are not the graph's: what a client holds besides its surfaces
//! ([ADR-0166](../../../docs/adr/0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)).

use rustc_hash::FxHashMap;
use yuna_types::ClientId;

use crate::{POOLS_PER_CLIENT, UNMAPPED_WINDOWS_PER_CLIENT};

/// What a client holds that is counted against a bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quota {
    /// A shared-memory pool, bounded by [`POOLS_PER_CLIENT`].
    Pools,
    /// A window not yet mapped, bounded by [`UNMAPPED_WINDOWS_PER_CLIENT`].
    UnmappedWindows,
}

impl Quota {
    fn bound(self) -> usize {
        match self {
            Quota::Pools => POOLS_PER_CLIENT,
            Quota::UnmappedWindows => UNMAPPED_WINDOWS_PER_CLIENT,
        }
    }
}

/// Whether a new object is counted or inert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Under its bound: counted until it is gone.
    Admitted,
    /// Past its bound: inert for its life, and never counted
    /// ([ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)).
    /// A pool closes its descriptor at once; a window is never drawn.
    Inert,
}

/// Each client's count of shared-memory pools and of windows not yet mapped. Buffers' memory, the
/// last of ADR-0164's bounds, is set at M2.16 with the memory a window it measures.
///
/// It counts, and keeps no ids: it cannot tell one object from another. The core calls
/// [`ClientQuotas::gone`] or [`ClientQuotas::mapped`] exactly once for each object it admitted,
/// when that object leaves the count, and never for an inert one. A second call for the same
/// object frees another object's slot: the client may then hold one more than the bound. The core
/// keeps, with each object, whether it is still counted.
///
/// A client with nothing counted has no entry, so that the map holds only clients that hold
/// something.
#[derive(Debug, Clone, Default)]
pub struct ClientQuotas {
    counts: FxHashMap<ClientId, Counts>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    pools: usize,
    unmapped_windows: usize,
}

impl Counts {
    fn of(&mut self, quota: Quota) -> &mut usize {
        match quota {
            Quota::Pools => &mut self.pools,
            Quota::UnmappedWindows => &mut self.unmapped_windows,
        }
    }

    fn is_empty(&self) -> bool {
        self.pools == 0 && self.unmapped_windows == 0
    }
}

impl ClientQuotas {
    /// No client counted.
    pub fn new() -> Self {
        ClientQuotas::default()
    }

    /// A client asks for a new pool or window: counts it, or answers that it is inert.
    pub fn admit(&mut self, client: ClientId, quota: Quota) -> Admission {
        let counts = self.counts.entry(client).or_default();
        let count = counts.of(quota);
        if *count >= quota.bound() {
            return Admission::Inert;
        }
        *count += 1;
        Admission::Admitted
    }

    /// An admitted pool, or an admitted window not yet mapped, is gone: destroyed. Called once for
    /// each, never for an inert one nor for a window already mapped; a second call frees another
    /// object's slot. A call with nothing counted does nothing.
    pub fn gone(&mut self, client: ClientId, quota: Quota) {
        let Some(counts) = self.counts.get_mut(&client) else {
            return;
        };
        let count = counts.of(quota);
        *count = count.saturating_sub(1);
        if counts.is_empty() {
            self.counts.remove(&client);
        }
    }

    /// An admitted window mapped for the first time: it is no longer counted, mapped windows being
    /// the layout's to bound. Called once for each window: the core does not call it when a window
    /// maps again after an unmap, since that window is no longer counted, and a second call would
    /// free another window's slot.
    pub fn mapped(&mut self, client: ClientId) {
        self.gone(client, Quota::UnmappedWindows);
    }

    /// The client is gone: everything it held is forgotten.
    pub fn client_gone(&mut self, client: ClientId) {
        self.counts.remove(&client);
    }
}
