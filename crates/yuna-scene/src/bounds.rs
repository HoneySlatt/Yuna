//! The bounds of [ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)'s
//! table. A bound reached is load, not a bug: the one node over it is inert, a view is refused, a
//! buffer is drawn whole, or what is least needed is merged or dropped; nothing ends a client
//! ([ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)).
//! Snapshots' bounds are [ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)'s
//! and [ADR-0202](../../../docs/adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)'s.

/// The nodes all clients together hold in a scene at most, created or only handed out
/// ([`Scene::new_node_id`](crate::Scene::new_node_id)). A client's node past it is inert.
///
/// Sixteen clients at [`NODES_PER_CLIENT`] each: far beyond a desktop, which holds a few hundred
/// nodes, while bounding the scene's memory. A node takes 280 bytes with its slot, a surface up to
/// 192 more of upload history: a full scene holds about 20 to 33 MiB of nodes.
pub const CLIENT_NODES: usize = 65_536;

/// The nodes reserved for Yuna's own drawing (the lock, the cursors, drag icons, uwui), beside
/// [`CLIENT_NODES`]: a client never takes them, so that the lock and the cursors are always
/// drawn, however many nodes clients hold. A Yuna node past it is inert.
///
/// 4,096: uwui's panels and Yuna's few fixed nodes, with room for every seat's cursor.
pub const YUNA_NODES: usize = 4_096;

/// The nodes one client holds at most. Its node past it is inert.
///
/// ADR-0164's surfaces a client: each surface is a node, and the core's own groups for a client's
/// windows stay within it.
pub const NODES_PER_CLIENT: usize = 4_096;

/// The levels a node lies below its root at most: a node deeper is inert.
///
/// 64 levels of subsurfaces (ADR-0164) and the core's groups above and around them: outputs,
/// workspaces, strips, columns, windows. It also bounds the latch's walk down the tree.
pub const GROUP_DEPTH: usize = 128;

/// The groups faded or rounded within one another that a list names at most
/// ([`RenderList::groups`](crate::RenderList::groups)). Of one deeper, the opacity goes to each of its
/// entries, and the corners stay square.
///
/// A workspace, a column, a window
/// ([ADR-0217](../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)):
/// the renderer may hold an image of the view's size for each.
pub const JOINED_DEPTH: usize = 3;

/// The entries of a faded or rounded group compared two by two at most, where it weighs, to tell
/// whether they are to be drawn apart; with more, they are.
///
/// A browser's window shows a handful of surfaces; 16 bounds a latch at 120 pairs a group.
pub const ENTRIES_COMPARED: usize = 16;

/// The entries of one render list at most. Past it, the bottom entries are left out: the latch
/// walks from the front, so the cursor and the lock, always in front, are never left out.
///
/// At 160 bytes an entry, a full list is 2.5 MiB, and its view's two records as much each; an
/// unbounded list, kept at its largest capacity for reuse, could be tens of MiB against the lowest
/// tier's 4 GiB.
pub const ENTRIES_PER_LIST: usize = 16_384;

/// The frames a view may have in flight at most: one, or two when the GPU climbs (ADR-0133). A
/// view latches no more lists than its frames in flight: with that many out, it does not latch
/// ([`Latch::Busy`](crate::Latch::Busy)).
pub const FRAMES_IN_FLIGHT: u8 = 2;

/// The render lists of one view's pool at most: its frames in flight plus one, ADR-0188's figure.
/// Since [`Scene::return_list`](crate::Scene::return_list) puts a list home within the call, the
/// last is never filled today and costs one empty list. Yuna gives lists back on its loop, one frame
/// in flight an output (ADR-0226); it is kept for a renderer that would return them from a task of
/// its own (ADR-0193).
pub const LISTS_PER_VIEW: usize = FRAMES_IN_FLIGHT as usize + 1;

/// The views of one scene at most. A view past it is refused
/// ([`ViewRefusal::TooManyViews`](crate::ViewRefusal::TooManyViews)).
///
/// Each output, its captures, and an SDR capture of HDR: 16 covers four outputs each with three
/// consumers.
pub const VIEWS: usize = 16;

/// The buffer ages a view keeps the damage of. A buffer older, or of an unknown age, is drawn
/// whole.
///
/// Mutter keeps 16 frames of damage, KWin 10, Smithay 4: 16 covers any swapchain a driver gives.
pub const BUFFER_AGES: usize = 16;

/// The rectangles of one age's damage at most. Past it, the pair whose union adds least area is
/// merged.
///
/// wlroots keeps 20, jay 32. One box past a smaller figure would redraw a 4K output for a few small
/// changes far apart, which costs lavapipe 10 to 12 ms.
pub const DAMAGE_RECTS: usize = 32;

/// The rectangles of one node's opaque region at most. Past it, the smallest are dropped: less is
/// hidden, never more.
///
/// A window's opaque region is one rectangle, or a few around rounded corners or a translucent
/// bar; 8 keeps a node small.
pub const OPAQUE_RECTS: usize = 8;

/// The rectangles of the region hidden by opaque nodes, built at each latch, at most. Past it,
/// the largest are kept: less is hidden, never more.
///
/// Mutter drops its opaque optimisation past 16 rectangles; 64 keeps the windows that matter,
/// the largest, while bounding what each entry's damage is cut by.
pub const HIDDEN_RECTS: usize = 64;

/// The generations of a surface's upload history at most, a box each. A texture older than the
/// history is uploaded whole.
///
/// A client draws into 2 to 4 buffers in turn: 8 generations cover a texture several frames
/// behind, as when a view latched while another drew.
pub const UPLOAD_HISTORY: usize = 8;

/// The colour descriptions of one scene at most, interned in one table
/// ([ADR-0186](../../../docs/adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)).
/// A node whose description would be the next is inert: never drawn in another's colours.
///
/// A desktop shows a handful (sRGB, an HDR video, a game's scRGB); 256 leaves room for clients
/// that each make their own, and keeps an index in one byte.
pub const DESCRIPTIONS: usize = 256;

/// The snapshots all clients together hold in a scene at most, and, counted apart, those Yuna
/// owns: a client never takes Yuna's. A snapshot past it is inert.
///
/// A closing window holds one while its effect plays, a resizing one another: 1,024 is every
/// window of a desktop of a few hundred closing and resizing at once. Provisional until Stage 6
/// designs the effects that use them, as every bound of snapshots
/// ([ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).
pub const SNAPSHOTS: usize = 1_024;

/// The snapshots one client holds at most: a quarter of [`SNAPSHOTS`], so that one program that
/// closes windows fast leaves the others theirs. Its snapshot past it is inert.
pub const SNAPSHOTS_PER_CLIENT: usize = 256;

/// The nodes frozen in all the clients' snapshots together at most, the groups that hold the
/// surfaces and fills counted too, and, counted apart, those frozen in Yuna's own. A snapshot that
/// would pass it is inert.
///
/// [`CLIENT_NODES`]: every node the clients may hold, frozen once. A frozen surface takes 313
/// bytes, counted by DHAT on `examples/bounds.rs`, and 32 for each rectangle of its opaque region:
/// full, 20.5 MB, 37 MB with every region at [`OPAQUE_RECTS`]; as much again for Yuna's own.
pub const SNAPSHOT_NODES: usize = CLIENT_NODES;

/// The screens of every output's pixels whose bytes snapshots may reference
/// ([`snapshot_budget`]).
///
/// A closing window and a resizing one each reference about their own size: eight screens is
/// eight windows as large as the output leaving at once, or a hundred usual ones. One 4K output
/// gives 253 MiB; the lowest tier's 1600 × 900 panel 44 MiB, 1.3 % of the memory its system sees;
/// Yuna's own as much again, counted apart.
pub const SNAPSHOT_SCREENS: u64 = 8;

/// One client's share of the snapshots' budget: one part in this many. Its snapshot past it is
/// inert.
///
/// A quarter, two screens of every output: one program's windows closing together still show,
/// and three others keep theirs.
pub const SNAPSHOT_CLIENT_SHARE: u64 = 4;

/// The bytes snapshots may reference where the outputs hold `pixels` pixels together:
/// [`SNAPSHOT_SCREENS`] screens at 4 bytes a pixel. The core gives it to the scene
/// ([`Scene::set_snapshot_budget`](crate::Scene::set_snapshot_budget)), again whenever an output
/// comes, goes or changes its mode.
pub const fn snapshot_budget(pixels: u64) -> u64 {
    pixels.saturating_mul(4 * SNAPSHOT_SCREENS)
}
