//! Yuna's retained scene: a tree of nodes changed by batches of typed operations, drawn by views
//! that each latch a recycled render list per frame and find its damage by comparing it with
//! their own record of the last
//! ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
//! [ADR-0186](../../../docs/adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)
//! to [ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md);
//! captures and the lock:
//! [ADR-0199](../../../docs/adr/0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md);
//! snapshots and previews:
//! [ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md),
//! [ADR-0202](../../../docs/adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md);
//! groups faded or rounded:
//! [ADR-0217](../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
//!
//! This crate is level 1 of the crate map
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)):
//! it depends on `yuna-types`, `yuna-colour` and `rustc-hash` alone. It holds no Wayland object and
//! no GPU object: a buffer is a [`BufferId`](yuna_types::BufferId) the core names.
//!
//! # The parts
//!
//! - [`Scene`]: the nodes, the tables of buffers and colour descriptions, and the views. The
//!   caller names each scene of its process ([`SceneId`]).
//! - [`Batch`]: the operations the core applies as one between two latches
//!   ([`Scene::apply`]). Ids come from [`Scene::new_node_id`] before a batch creates the nodes.
//! - Nodes, of five kinds: groups, which hold others back to front, optionally ordered along an
//!   [`Axis`] or snapping their corner to each view's pixels (a window's); surfaces, which show a
//!   client's buffer, placed as a subsurface, a window's root surface or an X11 window's
//!   ([`Placement`]); solid fills; snapshots, which keep drawing a window as it was
//!   ([`Batch::create_snapshot`]); and previews, which draw a live window again
//!   ([`Batch::create_preview`]). Each has a position relative to its parent, a size, an
//!   opacity and a clip; groups, surfaces and fills a corner radius; surfaces and fills also an
//!   opaque region and a colour description.
//! - Views ([`Scene::add_view`], [`ViewConfig`]): a root, a mapping to pixels (origin, [`Scale`]
//!   in 120ths, output [`Transform`]), frames in flight, final colour steps, a blend target, a
//!   [`Filter`] and the view whose image it may copy. [`Scene::configure_view`] changes one in
//!   place.
//! - [`Scene::latch`]: a view's frame as a [`RenderList`] of [`Entry`]s, with each entry's damage
//!   and the view's for each buffer age, where each entry hides what lies behind it
//!   ([`RenderList::opaque_pieces`]), which entries are together one picture, faded or rounded
//!   ([`RenderList::groups`]), and which are drawn through a snapshot or a preview
//!   ([`RenderList::throughs`]); [`Scene::return_list`] takes it back.
//! - [`Effects`]: what a call caused, in a buffer the caller owns: buffers released, nodes made
//!   inert.
//!
//! # What it promises
//!
//! - **One batch, one change.** A batch applies whole or not at all: every operation is checked
//!   against the tree as the earlier ones leave it before any applies. A refused batch changes
//!   nothing and names its first invalid operation ([`Refusal`]). What the check takes applies to
//!   every node, inert ones included: creations, destructions, moves in the tree and content
//!   generations, so that the tree is always the one the batches describe.
//! - **Damage found by comparison.** No view's damage is recorded when an operation applies: what
//!   applies records only a surface's own damage, the buffer pixels each content change touched,
//!   in its upload history (ADR-0133). A node keeps only values, among them when it last moved in
//!   the tree, a stamp the latch compares, since a change of order changes what shows where nodes
//!   overlap. Each view keeps its own record of its last list: the entry each node drew (where,
//!   how, its content's generation), and the latest stamp of it and of the nodes above it up to
//!   the view's root, the root's own not counted. The latch compares, through a slot index, adds
//!   each surface's own damage since the record (from its upload history, mapped through source,
//!   transform and destination, as far as a linear filter spreads it), damages the old place of
//!   what moved or went, and takes away what opaque entries in front hide, clipped by their
//!   rounded corners. An entry is unchanged when what the
//!   renderer is given of it is: a move that changes neither the pixels a node takes nor the
//!   part of its buffer shown there is none, and a change of its opaque region alone is one, since
//!   its opaque pieces are drawn otherwise than the rest of it. A node's damage is its own entry's
//!   and its view's: another view never sees it.
//! - **A group faded or rounded is one picture** (ADR-0217). A group below opacity 1, or whose
//!   corners are rounded, fades and rounds everything it holds together: what one of its entries
//!   hides of another never shows through. The list names it with its entries, its opacity, its
//!   corners, and where they weigh ([`JoinedGroup::weighs`]): all it shows when it is faded, its
//!   corners' squares when it is not. There, its opaque entries hide what lies behind them inside
//!   the group alone; elsewhere it is as if it were not there. The list also says whether, where it
//!   weighs, some pixel shows several of its entries ([`JoinedGroup::apart`]): the renderer then
//!   needs an image. That depends on what is shown, never on what changed, and a change of it is in
//!   the damage. A group at opacity 1 with square corners is not named.
//! - **Damage by buffer age.** A list gives what to draw again into a buffer of each age up to
//!   [`BUFFER_AGES`]; older is drawn whole, as is a view's first list.
//! - **A view sees its root in the root's own space.** The root's own position is not counted:
//!   its corner is the origin from which the view's origin is measured, so that a view rooted at
//!   a window (a window's capture, picture in picture) shows it in the same place wherever the
//!   window lies, and its move changes nothing there. Nor is its place in the tree: the window
//!   raised, lowered or put under another group changes nothing there either. The root's size
//!   still bounds what it draws, as any group's box, and its own opacity and clip count; those
//!   of the nodes above it do not, but their marks do. A root no output could draw, under an
//!   inert node or an id past a bound, draws nothing in its view either. An output's root lies at
//!   the origin, where it makes no difference.
//! - **The lock** (ADR-0108). [`Batch::set_locked`] locks or unlocks the scene when its batch
//!   applies, after its operations; a refused batch does not. While locked, every view, one added
//!   during the lock included, draws only its root, if it is marked shown while locked
//!   ([`Batch::set_shown_locked`]), or else its root's direct children so marked, each whole; the
//!   rest is black, the empty background. Nothing else is drawn, however deep a marked node lies.
//!   Only Yuna's own nodes may be marked ([`Refusal::NotYuna`]). Every list says whether it was
//!   latched locked ([`RenderList::locked`]). A lock or an unlock draws every view's next list
//!   whole, so that no buffer mixes pixels drawn locked and unlocked; a root the lock hides is
//!   never an entry, its filter's marks covering the children the lock shows, but it is named among
//!   the list's groups if it fades or rounds them.
//! - **The filter, after the lock** ([`Filter`]). A node marked a cursor or a drag icon
//!   ([`Batch::set_cursor`]) is left out whole by a view whose filter leaves cursors out. A node
//!   marked never captured ([`Batch::set_never_captured`]) is drawn by a view that blanks such
//!   nodes as one opaque black fill at its own place, cut as any entry is, whatever its own opacity
//!   and corners, faded and rounded with the groups that hold it (but for a group within
//!   [`JOINED_DEPTH`] faded or rounded others, whose fade it does not take), and nothing below it is
//!   walked: a change inside it damages nothing in that view, a move or a new size of it does. A
//!   mark covers
//!   what the node holds, in a view rooted below it too: a window inside a group never captured is
//!   blanked in its own capture, and a view rooted inside the cursors' group draws nothing when its
//!   filter leaves the cursors out. An output's filter acts on no mark, and its walk reads none.
//! - **A capture copies its output's image when it would draw the same** ([`ViewConfig::copies`]).
//!   Its list names the output's last frame ([`RenderList::copy_of`]) when the output exists,
//!   walked at the scene's current revision (its latch gave a list or found nothing changed),
//!   draws the same root through the same mapping, size, final steps and target, and neither
//!   view's filter left anything out of its last walk. The capture's entries and damage are its
//!   own either way, its damage counted from its own last list. A view never copies itself.
//! - **A snapshot at its window's place draws exactly what the window drew** (ADR-0202), at any
//!   scale and transform: it is a copy of the window's group and all it holds, walked as the live
//!   tree is. Nothing that becomes of the window changes it. At another size, the window is
//!   stretched to it, two edges that touched still touching.
//! - **A preview is its live window**: what the window holds at each latch, its commits and its
//!   changes, stretched to the preview's size, and nothing once the window is gone. It holds no
//!   buffer.
//! - **Both keep to the window's marks and to the lock.** A capture blanks them, whole, where it
//!   blanks their window, a snapshot's even once the window is gone; neither draws anything while
//!   the scene is locked. Neither is drawn inside another, so that a preview never draws itself.
//! - **An entry drawn through one names the window's node**, so that a list may name a node several
//!   times. The entries drawn through one lie next to each other, one run of the list: together
//!   they are its image, for an effect that needs one.
//! - **A view changed in place** ([`Scene::configure_view`]), its configuration checked as a new
//!   view's. A new scale, transform, size, final steps or target draws its next list whole; a
//!   new root, origin, filter or view to copy is found by comparison. New frames in flight hold
//!   from its next latch, its lists out still counted against them. Its lists out keep what they
//!   were latched with.
//! - **A view drawn whole when asked** ([`Scene::draw_whole`]), for a buffer that lost its image:
//!   its next latch gives a list though nothing changed.
//! - **Nothing changed, nothing done.** A latch with no batch applied since the view's last
//!   returns [`Latch::Unchanged`] at once, and one whose walk finds nothing it shows changed
//!   returns it too, unless the view is to be drawn whole.
//! - **Placement** (ADR-0187), as today's path places windows, which the held captures pin. Per
//!   view, a group that snaps its corner, a window's, is placed at its position summed down the
//!   tree in `f64`, snapped once to the view's pixels, halves going up (an exact half at a
//!   negative position too, where `f64::round` would go down). A window's root surface
//!   ([`Placement::Root`]) lies at that corner less its geometry's offset rounded up, at its own
//!   size; what else the group holds is placed by its edges relative to the root surface's
//!   corner, so that two subsurfaces side by side share their edge. An X11 window's surface
//!   ([`Placement::X11`]) has its corner rounded so too, and each far edge rounded once from the
//!   window's corner. Nothing inside a window changes size while it moves. Culling is done in
//!   floats and 64-bit integers before a place is cut to 32 bits: a node's destination in a list
//!   reaches at most 2^30 pixels from the view's top-left pixel, the source it shows cut with it,
//!   so that what is drawn lies where the whole would. A place past 64 bits of pixels is cut there
//!   first, its content squeezed into what is left.
//! - **A group's box bounds what it holds.** A group's position and size are its box: the walk
//!   skips a group whose box misses the view whole, and nothing below it is drawn outside it.
//! - **Damage wide enough for a linear filter.** A surface's change covers every pixel whose
//!   centre lies within a texel's spacing of a changed texel's centre, those a texel past the
//!   source included: about k / 2 + 1 / 2 pixels past the change when its buffer is shown k times
//!   larger, and never less than a pixel when it is not shown pixel for pixel. A renderer that
//!   filters a reduction through mipmaps may reach farther.
//! - **Ordered groups** (ADR-0189). The children of a group ordered along an axis are kept in
//!   order of position, re-sorted when one moves; they are drawn in that order, the last in front.
//!   The latch finds the first that may show by binary search, so a strip costs the logarithm of
//!   its children plus what it draws. A group keeps its children in chunks of at most 128, so
//!   that putting one in or taking one out moves a chunk, not every child after it.
//! - **Release in two steps** (ADR-0188). The scene counts each buffer's uses: one by the tree
//!   while a surface shows it, one for each surface a snapshot froze showing it, one by each entry
//!   of a list out. A list returned ends its uses; a buffer replaced or a node destroyed ends the
//!   tree's; a snapshot destroyed, or made inert past a bound, ends its own. Each buffer is listed
//!   released once, when its last use ends, at the end of the call: a buffer dropped and taken
//!   again within one batch is not released. A removed view's lists still release their buffers
//!   when returned. A list carries its scene's [`SceneId`]: returned to another scene, it ends no
//!   use there.
//! - **No more lists out than frames in flight** (ADR-0188). A view with as many lists out as its
//!   frames in flight does not latch ([`Latch::Busy`]); its pool holds one list more. Its frames
//!   in flight lowered while lists are out, every list out stays counted until it returns.
//! - **Uploads.** Each surface keeps the boxes of its last [`UPLOAD_HISTORY`] content changes; an
//!   entry whose content changed carries them, so that the renderer uploads only what changed
//!   since the generation its texture holds ([`RenderList::upload`]).
//! - **Colour descriptions interned** (ADR-0186): equal descriptions share one index of one table,
//!   counted by the nodes that use them. A list carries the table as it was at its latch; the
//!   latch copies indices and never compares descriptions.
//! - **No allocation in a warm latch.** A list's storage, the view's records and the latch's
//!   scratch keep their capacity: a latch of a scene whose shape and changes it has met before
//!   allocates nothing. A list's damage, for one, grows until its view knows its
//!   [`BUFFER_AGES`] ages. Applying a batch may allocate: a new node, a new group's children. So
//!   may configuring a view: a list added to its pool.
//!
//! # Its bounds
//!
//! ADR-0188's table, each a constant whose documentation says why its figure:
//! [`CLIENT_NODES`], [`YUNA_NODES`], [`NODES_PER_CLIENT`], [`GROUP_DEPTH`], [`ENTRIES_PER_LIST`],
//! [`FRAMES_IN_FLIGHT`] and [`LISTS_PER_VIEW`], [`VIEWS`], [`BUFFER_AGES`], [`DAMAGE_RECTS`],
//! [`OPAQUE_RECTS`], [`HIDDEN_RECTS`], [`UPLOAD_HISTORY`] and [`DESCRIPTIONS`]; ADR-0217 adds
//! [`JOINED_DEPTH`] and [`ENTRIES_COMPARED`]. A bound reached is
//! load: the one node over it is made inert, never drawn, its buffer released at once, its later
//! operations accepted and ignored but for those that shape the tree (its moves, its destruction,
//! a child created under it) and its content's generation, which apply as to any node. An id
//! handed out past a node bound names no slot, but a node created or moved under it hangs there,
//! undrawn, until it is destroyed with it: the scene keeps a list of them for each such id, one
//! slot a node. A view past its bound is refused; a view with its frames in flight out does not
//! latch; a list past its bound leaves its bottom entries out; damage past its bound merges; an
//! opaque or hidden region past its bound keeps its largest rectangles, hiding less, never more; a
//! faded or rounded group within too many others fades its entries one by one, its corners square,
//! and one that shows too many entries to compare is drawn apart.
//!
//! Snapshots have bounds of their own (ADR-0198, ADR-0202): how many there are ([`SNAPSHOTS`],
//! [`SNAPSHOTS_PER_CLIENT`]), the nodes they froze ([`SNAPSHOT_NODES`]), and the bytes of the
//! buffers they reference, each buffer once, against a budget the core gives
//! ([`Scene::set_snapshot_budget`], [`snapshot_budget`]), a quarter of it for one client at most
//! ([`SNAPSHOT_CLIENT_SHARE`]). They are checked when a snapshot is made: past one, it is inert and
//! holds nothing, and one moved past [`GROUP_DEPTH`] gives up what it held. Yuna's own snapshots
//! have the same bounds, counted apart from the clients'. [`Scene::client_snapshots`] and
//! [`Scene::snapshots_of`] tell what is held. The scene ends no other by itself: the core gives
//! each its end.
//!
//! # Its costs
//!
//! Counted in instructions by the parity job, on the example `latch` (ADR-0189), whose baseline
//! holds the figures; untimed.
//!
//! - **Not in proportion to what changed:** a latch that has a batch to show walks every node its
//!   view shows and compares every entry with its record, about 1,100 instructions an entry, the
//!   case's batch and the list's return counted: at 1,500 drawn windows, 3,000 entries, each
//!   window's root surface at an offset, 3.3 to 3.5 million instructions a case whatever changed,
//!   6.9 million when the camera moves every entry (`docs/measurements.md`). When it gives a list,
//!   it copies every entry into it, and returning the list ends each entry's use of its buffer. A
//!   snapshot and a preview cost what their window's nodes cost, drawn in the view or not, and some
//!   420 instructions an entry more, for a record found through a map. Only a group outside the
//!   view, and an ordered group's children outside it, are skipped, and, for a capture, what its
//!   filter leaves out or blanks. Every latch reads its root's ancestors once, at most
//!   [`GROUP_DEPTH`], none for an output's root; a capture's walk reads each node's marks, an
//!   output's none, and the lock is read at the root alone.
//! - **For each group faded or rounded:** its entries where it weighs are compared two by two,
//!   [`ENTRIES_COMPARED`] at most, and the pieces they hide are cut where it weighs. Any other
//!   group costs one comparison.
//! - **In proportion to what changed:** the second pass reads the changed entries and the opaque
//!   pieces in front of them; the region opaque entries hide takes only the pieces that overlap
//!   some damage behind them, and it is not built once the damage covers the view. Each view's
//!   damage merges a few rectangles at a time: those whose union is a rectangle are joined before
//!   the set merges any pair by area. A latch with no batch applied since the last returns at
//!   once.
//! - **Applying a batch** costs its operations, but for a snapshot made, which copies every node of
//!   its window, those outside the window's box included, and gives them all back when it is
//!   destroyed; and for an ordered group, where putting a child in or taking one out reads the
//!   chunks' lengths and moves one chunk, and finding a child among several at the same place reads
//!   them. Two operations read every child of a group: a new axis, which stamps each child, and
//!   sorts them when it orders the group, and, in an ordered group, a child of the greatest length
//!   leaving or shrinking when no other has that length, which finds the longest again (a strip's
//!   one wide column closed or narrowed). A window's root surface leaving its group, or no longer
//!   marked so, reads the group's children for another. Destroying an id handed out past a bound,
//!   or moving a node out from under one, reads what hangs under it. The check's map of the nodes a
//!   batch touched is kept from batch to batch, and dropped only when one far larger batch grew it
//!   past four times what the last batch used: steady batches of any size allocate nothing once
//!   warm.
//!
//! # Its failure behaviour
//!
//! Bad input never panics: a finite value of any size is placed without overflow. A batch with an
//! invalid operation is refused whole: an unknown, stale or uncreated node, a cycle, a child under
//! a node that is not a group, a snapshot or a preview of such a node, an operation for another
//! kind of node, a value not finite, negative or out of range, a buffer of no bytes, a content
//! generation that does not grow, a client's node marked shown while locked; nothing of it applies,
//! its lock included. A latch or a call on an unknown view returns [`UnknownView`]; a view with a
//! bad configuration is refused ([`ViewRefusal`]), and a view configured badly, or not there, is
//! left as it was. A view that names a removed view to copy draws itself. A list of another scene
//! is dropped and ends no use.
//!
//! # What it never does
//!
//! It reads no clock, starts no thread, holds no global and no `unsafe` code. It never waits on the
//! renderer: lists go out and come back by the caller's hand. It never compares colour
//! descriptions at a latch. It never draws: the renderer reads the lists.
//!
//! # Transforms
//!
//! A buffer's transform turns its source rectangle onto its surface, and a view's turns its image
//! into its pixels; an entry's transform is the buffer's, then the view's. A client's
//! `wl_surface.set_buffer_transform` names the transform it applied to its content, the inverse
//! of the turn onto the surface: the core passes `Rotate270` for its `Rotate90` and `Rotate90`
//! for its `Rotate270`; a half turn and each flipped transform are their own inverse
//! ([`Batch::set_buffer_transform`]). On normalised
//! coordinates `(a, b)`, each from 0 to 1, `a` across and `b` down: `Rotate90` takes `(a, b)` to
//! `(b, 1 − a)`, a quarter turn counter-clockwise; `Rotate180` to `(1 − a, 1 − b)`; `Rotate270`
//! to `(1 − b, a)`; `Flipped` to `(1 − a, b)`, and each flipped one flips first, then turns.
//!
//! [`Scale`]: yuna_types::Scale
//! [`Transform`]: yuna_types::Transform

#![forbid(unsafe_code)]

mod apply;
mod batch;
mod bounds;
mod effects;
mod groups;
mod ids;
mod latch;
mod list;
mod nodes;
mod refusal;
mod region;
mod scene;
mod snapshots;
mod tables;
#[cfg(test)]
mod tests;
mod transform;
mod view;

pub use batch::{Axis, Batch, BufferSize, Colour, NewBuffer, Placement, ZOrder};
pub use bounds::{
    BUFFER_AGES, CLIENT_NODES, DAMAGE_RECTS, DESCRIPTIONS, ENTRIES_COMPARED, ENTRIES_PER_LIST,
    FRAMES_IN_FLIGHT, GROUP_DEPTH, HIDDEN_RECTS, JOINED_DEPTH, LISTS_PER_VIEW, NODES_PER_CLIENT,
    OPAQUE_RECTS, SNAPSHOT_CLIENT_SHARE, SNAPSHOT_NODES, SNAPSHOT_SCREENS, SNAPSHOTS,
    SNAPSHOTS_PER_CLIENT, UPLOAD_HISTORY, VIEWS, YUNA_NODES, snapshot_budget,
};
pub use effects::Effects;
pub use groups::JoinedGroup;
pub use ids::{DescriptionIndex, NodeId, Owner, SceneId, ViewId};
pub use latch::Latch;
pub use list::{Content, Damage, Entry, RenderList, Through, ThroughRun, Upload};
pub use refusal::{Bound, Inert, NodeState, Refusal, UnknownView, ViewRefusal};
pub use scene::Scene;
pub use snapshots::SnapshotLoad;
pub use view::{Filter, ViewConfig};
