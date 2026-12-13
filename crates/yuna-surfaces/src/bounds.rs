//! The bounds of [ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)
//! and the transactions' timeout of
//! [ADR-0165](../../../docs/adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md).
//! Over a bound, Yuna merges a surface's newest waiting updates or makes the one object inert; it
//! never ends the client, since losing a window is better than losing the application and its
//! user's data. M2.16, which wires the crate, checks each figure against real clients.

use std::time::Duration;

/// The content updates a surface holds waiting at most. A commit past it merges into the newest
/// one waiting ([`Surfaces::commit`](crate::Surfaces::commit)), so that the client loses
/// intermediate frames, never its connection.
///
/// Mesa's Wayland swapchain keeps 3 images with `fifo-v1`, 4 for mailbox, and with
/// `commit-timing-v1` makes about two commits a present, so a usual swapchain has 6 to 8 updates
/// waiting at most. 32 covers a 16-image swapchain with `commit-timing-v1`; at 60 Hz it is more
/// than half a second queued, which only a client gone wrong reaches.
pub const QUEUE_PER_SURFACE: usize = 32;

/// The surfaces of one client that the store holds at most. A surface past it is inert: it
/// exists for the client and is never drawn
/// ([`Surfaces::create`](crate::Surfaces::create)).
///
/// With [`QUEUE_PER_SURFACE`], it bounds the updates one client can keep waiting at
/// 4,096 × 32 = 131,072. ADR-0164's figure, a power of two above the 1,000 windows a client may
/// have ([`UNMAPPED_WINDOWS_PER_CLIENT`]) so that each may hold a few subsurfaces and popups.
pub const SURFACES_PER_CLIENT: usize = 4_096;

/// The subsurfaces a window holds at most: the descendants of a root surface, at every depth.
/// A subsurface past it is inert ([`Surfaces::set_parent`](crate::Surfaces::set_parent)).
///
/// A window is one thing on screen; the protocol's example, a video player, puts its video and its
/// decorations in separate surfaces. 1,024 leaves room far beyond such uses, and bounds what a walk
/// of one window's tree may visit.
pub const SUBSURFACES_PER_WINDOW: usize = 1_024;

/// The levels of subsurfaces below a window's root surface at most: a subsurface 65 levels down is
/// inert ([`Surfaces::set_parent`](crate::Surfaces::set_parent)).
///
/// A tree's depth is what a walk from a surface to its root costs, at each change of a parent.
/// 64 keeps that walk short while leaving room far beyond the protocol's example, a video's surface
/// one level below its window.
pub const SUBSURFACE_DEPTH: usize = 64;

/// The shared-memory pools of one client that Yuna keeps at most. A pool past it is inert: its
/// descriptor is closed at once and its buffers are never drawn
/// ([`ClientQuotas::admit`](crate::ClientQuotas::admit)).
///
/// Each pool holds a descriptor and a mapping of the client's memory. 1,024 bounds the descriptors
/// one client makes Yuna hold, while leaving about one pool for each of the 1,000 windows a client
/// may have.
pub const POOLS_PER_CLIENT: usize = 1_024;

/// The windows of one client not yet mapped that Yuna keeps at most. A window past it is inert
/// ([`ClientQuotas::admit`](crate::ClientQuotas::admit)).
///
/// [ADR-0131](../../../docs/adr/0131-bounds-on-what-a-client-or-an-agent-may-ask.md)'s figure for
/// the windows a client may have in the layout: a window not yet mapped is counted until it maps,
/// so that a client cannot hold an unbounded number of them outside the layout's own bound.
pub const UNMAPPED_WINDOWS_PER_CLIENT: usize = 1_000;

/// How long a transaction across windows waits for its members
/// ([`Surfaces::open_transaction`](crate::Surfaces::open_transaction)).
///
/// sway's figure; niri waits 300 ms. 200 ms favours fluidity: a slow window shows briefly at its
/// old size rather than the whole column frozen, and a hung client costs the layout one timeout
/// since a late member is left out of the next transactions.
pub const TRANSACTION_TIMEOUT: Duration = Duration::from_millis(200);
