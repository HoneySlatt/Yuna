//! A batch of typed operations: the only way the scene changes
//! ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
//! The caller owns one and reuses it; its lists keep their capacity, so that writing a batch of a
//! size seen before allocates nothing.

use std::ops::Range;

use yuna_colour::description::Description;
use yuna_types::{BufferId, BufferRect, BufferSourceRect, Point, Rect, Size, Transform};

use crate::NodeId;

/// The axis an ordered group's children lie along
/// ([ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Left to right, by their horizontal position: a strip of columns.
    Horizontal,
    /// Top to bottom, by their vertical position.
    Vertical,
}

/// Where among its siblings a node goes, back to front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ZOrder {
    /// In front of every sibling.
    Top,
    /// At this index from the back: 0 behind every sibling. An index past the last puts it on top.
    At(usize),
}

/// How a surface is placed in the window it lies in, in each view's pixels
/// ([ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)).
/// The corner it is placed from is the nearest above it: the root surface's corner when its group
/// holds one, else the corner of the nearest group that snaps its own (a window's), else the
/// view's origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Placement {
    /// Each edge rounded to the nearest pixel, halves up, from that corner: a subsurface, so that
    /// two side by side share their edge. The default.
    #[default]
    Edges,
    /// A Wayland window's root surface: its corner at its group's corner plus its position,
    /// rounded down, which is the window's corner less its geometry's offset rounded up; its size
    /// its own, rounded. Its group's other children, and what they hold, are placed from its
    /// corner, so that its subsurfaces lie by their edges relative to it. A group's root is its
    /// child marked so; were several marked, the one marked or put there last, and once it
    /// leaves, the backmost of the others.
    ///
    /// The core puts a window's surfaces in its window's group, each at its offset from the
    /// window's corner: the root surface at its geometry's offset, negated; a subsurface there
    /// plus its offsets from the root surface, summed down its parents.
    Root,
    /// An X11 window's surface: its corner as a root surface's, its far edges each rounded once
    /// from that corner above it, so that the window keeps the width its rectangle gives it
    /// whatever its offset (`crates/yuna/src/render/x11_surface.rs`). It places nothing else.
    /// A far edge that lies exactly half way between two pixels rounds up here; today's
    /// arithmetic in floats can land just under the half at some XWayland scales (140/120 on an
    /// output at 1.25), and draws the window a pixel narrower there. At XWayland scales of 1,
    /// 1.25, 1.5, 1.75 and 2 both agree.
    X11,
}

/// A solid fill's colour: red, green, blue and alpha, not premultiplied, in the node's colour
/// description's encoding (sRGB's when it has none). Each finite, alpha from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Colour {
    /// Red.
    pub red: f32,
    /// Green.
    pub green: f32,
    /// Blue.
    pub blue: f32,
    /// Alpha: 0 transparent, 1 opaque.
    pub alpha: f32,
}

/// A buffer's size in its own pixels, before its transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferSize {
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

/// A buffer a surface shows: its id, named by the core, its size and the memory it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NewBuffer {
    /// The buffer.
    pub id: BufferId,
    /// Its size in pixels, each side at least 1.
    pub size: BufferSize,
    /// The bytes of memory it takes, at least 1: a dmabuf's planes, or Yuna's own copy of a
    /// shared-memory buffer. The scene knows no format, so the core gives it; snapshots are bounded
    /// by it ([`Batch::create_snapshot`]). One buffer has one figure: while the scene uses it, the
    /// first given holds.
    pub bytes: u64,
}

/// The kinds of node a batch creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewKind {
    Group,
    Surface,
    Fill,
    /// Of this group.
    Snapshot(NodeId),
    /// Of this group.
    Preview(NodeId),
}

/// One operation of a batch. The scene checks every operation of a batch before it applies any.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Create {
        node: NodeId,
        parent: Option<NodeId>,
        z: ZOrder,
        kind: NewKind,
    },
    Destroy {
        node: NodeId,
    },
    Move {
        node: NodeId,
        parent: Option<NodeId>,
        z: ZOrder,
    },
    Position {
        node: NodeId,
        position: Point,
    },
    Size {
        node: NodeId,
        size: Size,
    },
    Opacity {
        node: NodeId,
        opacity: f32,
    },
    Clip {
        node: NodeId,
        clip: Option<Rect>,
    },
    Radius {
        node: NodeId,
        radius: f64,
    },
    Opaque {
        node: NodeId,
        rects: Range<usize>,
    },
    Description {
        node: NodeId,
        /// An index into the batch's descriptions.
        description: Option<usize>,
    },
    Colour {
        node: NodeId,
        colour: Colour,
    },
    Axis {
        node: NodeId,
        axis: Option<Axis>,
    },
    SnapsCorner {
        node: NodeId,
        snaps: bool,
    },
    Source {
        node: NodeId,
        source: Option<BufferSourceRect>,
    },
    Transform {
        node: NodeId,
        transform: Transform,
    },
    Placement {
        node: NodeId,
        placement: Placement,
    },
    Buffer {
        node: NodeId,
        buffer: Option<NewBuffer>,
        generation: u64,
        damage: Range<usize>,
    },
    Damage {
        node: NodeId,
        generation: u64,
        damage: Range<usize>,
    },
    NeverCaptured {
        node: NodeId,
        never: bool,
    },
    Cursor {
        node: NodeId,
        cursor: bool,
    },
    ShownLocked {
        node: NodeId,
        shown: bool,
    },
}

impl Op {
    /// The node the operation acts on.
    pub(crate) fn node(&self) -> NodeId {
        match *self {
            Op::Create { node, .. }
            | Op::Destroy { node }
            | Op::Move { node, .. }
            | Op::Position { node, .. }
            | Op::Size { node, .. }
            | Op::Opacity { node, .. }
            | Op::Clip { node, .. }
            | Op::Radius { node, .. }
            | Op::Opaque { node, .. }
            | Op::Description { node, .. }
            | Op::Colour { node, .. }
            | Op::Axis { node, .. }
            | Op::SnapsCorner { node, .. }
            | Op::Source { node, .. }
            | Op::Transform { node, .. }
            | Op::Placement { node, .. }
            | Op::Buffer { node, .. }
            | Op::Damage { node, .. }
            | Op::NeverCaptured { node, .. }
            | Op::Cursor { node, .. }
            | Op::ShownLocked { node, .. } => node,
        }
    }
}

/// Operations applied as one between two latches
/// ([`Scene::apply`](crate::Scene::apply)): all of them, or, if one is invalid, none. The caller
/// owns it and reuses it: [`Batch::clear`] keeps its capacity.
///
/// A node is created with its position at the origin of its parent, its size empty, opacity 1, no
/// corner radius, no clip, no opaque region and no colour description; a surface with no buffer,
/// the whole buffer as its source, no transform and placed by its edges; a fill transparent
/// black; a group neither ordered nor snapping its corner. A group's box bounds what it holds
/// ([`Scene`](crate::Scene)'s documentation): set its size, and a snapshot's or a preview's, which
/// its window is stretched to.
#[derive(Debug, Default)]
pub struct Batch {
    pub(crate) ops: Vec<Op>,
    pub(crate) damage: Vec<BufferRect>,
    pub(crate) opaque: Vec<Rect>,
    pub(crate) descriptions: Vec<Description>,
    /// Whether the batch locks the scene, unlocks it, or leaves it as it is.
    pub(crate) locked: Option<bool>,
}

impl Batch {
    /// An empty batch.
    pub fn new() -> Batch {
        Batch::default()
    }

    /// Forgets its operations, keeping its capacity.
    pub fn clear(&mut self) {
        self.ops.clear();
        self.damage.clear();
        self.opaque.clear();
        self.descriptions.clear();
        self.locked = None;
    }

    /// Its count of operations. A refusal names an operation by its index in this order.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Whether it holds no operation and does not lock or unlock the scene.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.locked.is_none()
    }

    /// Locks the scene, or unlocks it, when the batch applies, after its operations; the last call
    /// of a batch wins, and a refused batch changes nothing
    /// ([ADR-0108](../../../docs/adr/0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)).
    /// While it is locked, every view draws only the nodes marked shown while locked
    /// ([`Batch::set_shown_locked`]) that hang directly under its root, or its whole root if the
    /// root is marked; the rest of its image is black. Every list latched while locked says so
    /// ([`RenderList::locked`](crate::RenderList::locked)). A view added while the scene is locked
    /// is locked from its first list.
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = Some(locked);
    }

    /// Marks a node never captured, with all it holds, or no longer: a view whose filter blanks
    /// such nodes ([`Filter::blank_never_captured`](crate::Filter::blank_never_captured)) draws an
    /// opaque black fill in its place, cut as the node is, and nothing below it. A change inside it
    /// damages nothing there. Any node may be marked.
    pub fn set_never_captured(&mut self, node: NodeId, never: bool) {
        self.ops.push(Op::NeverCaptured { node, never });
    }

    /// Marks a node a cursor or a drag icon, with all it holds, or no longer: a view whose filter
    /// leaves cursors out ([`Filter::cursors`](crate::Filter::cursors)) draws nothing of it. Any node
    /// may be marked.
    pub fn set_cursor(&mut self, node: NodeId, cursor: bool) {
        self.ops.push(Op::Cursor { node, cursor });
    }

    /// Marks a node of Yuna's own shown while the scene is locked, with all it holds, or no longer
    /// ([`Batch::set_locked`]): the lock's group of an output, holding the locker's surface or
    /// Yuna's dead-locker screen, and the cursors' group. Only a node of
    /// [`Owner::Yuna`](crate::Owner::Yuna) may be marked: a client's node refuses the batch
    /// ([`Refusal::NotYuna`](crate::Refusal::NotYuna)). A marked node shows while locked when it
    /// hangs directly under a view's root, or is that root.
    pub fn set_shown_locked(&mut self, node: NodeId, shown: bool) {
        self.ops.push(Op::ShownLocked { node, shown });
    }

    /// Creates a group: a node that holds others, its children, drawn back to front. `node` is an
    /// id from [`Scene::new_node_id`](crate::Scene::new_node_id) not yet created; `parent` a group,
    /// or `None` for a root, which a view may show. In an ordered group, `z` is not used: the
    /// children are kept in order of position. Under an id handed out past a bound, the node hangs
    /// undrawn until that id is destroyed.
    pub fn create_group(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder) {
        self.create(node, parent, z, NewKind::Group);
    }

    /// Creates a surface: a node that shows a client's buffer. As [`Batch::create_group`].
    pub fn create_surface(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder) {
        self.create(node, parent, z, NewKind::Surface);
    }

    /// Creates a solid fill: a node of one colour. As [`Batch::create_group`].
    pub fn create_fill(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder) {
        self.create(node, parent, z, NewKind::Fill);
    }

    /// Creates a snapshot of `window`, a group: a node that keeps drawing what the group draws at
    /// this point of the batch, whatever becomes of it: a closed window's last image, the old
    /// image under a resize's crossfade
    /// ([ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).
    /// As [`Batch::create_group`] for `node`, `parent` and `z`.
    ///
    /// It freezes every surface and fill below the group, where and how each is drawn, with a use
    /// of each buffer, held until the snapshot is destroyed or made inert; the group's own size, opacity, clip
    /// and whether it snaps its corner; and the marks of the group and of those above it, so that
    /// a capture blanks it as it blanked the window. It freezes no snapshot and no preview below
    /// the group. It copies them at once: the cost of the group's nodes. A group no output could
    /// draw, under an inert node or an id past a bound, freezes as nothing.
    ///
    /// It draws them stretched from the group's size to its own: set its size, the group's to
    /// draw it as it was. At the group's place and size, under the same parent, it draws exactly
    /// what the group drew. It shows nothing while the scene is locked.
    ///
    /// It counts against the bounds of the owner of `node`: the window's client for its window, or
    /// Yuna for what is Yuna's own. Past one it is inert ([`Bound`](crate::Bound)), holding
    /// nothing, and so is one moved too deep. The scene ends no other: destroy it when its effect
    /// ends.
    pub fn create_snapshot(
        &mut self,
        node: NodeId,
        parent: Option<NodeId>,
        z: ZOrder,
        window: NodeId,
    ) {
        self.create(node, parent, z, NewKind::Snapshot(window));
    }

    /// Creates a preview of `window`, a group: a node that draws the live group again, stretched
    /// from its size to the preview's own, as the overview and Alt-Tab show windows
    /// ([ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).
    /// As [`Batch::create_group`] for `node`, `parent` and `z`.
    ///
    /// It holds no buffer: it draws what the group holds at each latch, its commits and its
    /// changes with it. It shows the group in the group's own space, as a view rooted at it does:
    /// the group's size, opacity and clip count, its place does not. It snaps its corner. It draws
    /// no snapshot and no preview below the group. Marks cover it: a capture that blanks the
    /// window blanks its preview. It draws nothing once its window is destroyed, while no output
    /// could draw the window, nor while the scene is locked.
    pub fn create_preview(
        &mut self,
        node: NodeId,
        parent: Option<NodeId>,
        z: ZOrder,
        window: NodeId,
    ) {
        self.create(node, parent, z, NewKind::Preview(window));
    }

    fn create(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder, kind: NewKind) {
        self.ops.push(Op::Create {
            node,
            parent,
            z,
            kind,
        });
    }

    /// Destroys a node and everything below it; their ids become stale. An id handed out and not
    /// created is given back; one handed out past a bound destroys what hangs under it.
    pub fn destroy(&mut self, node: NodeId) {
        self.ops.push(Op::Destroy { node });
    }

    /// Moves a node under `parent`, a group, or makes it a root (`None`), at `z` among its new
    /// siblings: a restack when the parent stays.
    pub fn move_node(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder) {
        self.ops.push(Op::Move { node, parent, z });
    }

    /// Sets a node's position, its top-left corner relative to its parent's, in logical units;
    /// finite.
    pub fn set_position(&mut self, node: NodeId, position: Point) {
        self.ops.push(Op::Position { node, position });
    }

    /// Sets a node's size in logical units; finite, neither side negative.
    pub fn set_size(&mut self, node: NodeId, size: Size) {
        self.ops.push(Op::Size { node, size });
    }

    /// Sets a node's opacity, from 0 to 1. A group's fades what it holds as one picture: what a child
    /// hides of another stays hidden.
    pub fn set_opacity(&mut self, node: NodeId, opacity: f32) {
        self.ops.push(Op::Opacity { node, opacity });
    }

    /// Sets a node's clip, a rectangle relative to its own corner, in logical units, finite, its
    /// sides not negative; or none. What lies outside it is not drawn.
    pub fn set_clip(&mut self, node: NodeId, clip: Option<Rect>) {
        self.ops.push(Op::Clip { node, clip });
    }

    /// Sets the radius of the rounded corners of a group's, a surface's or a fill's box, in logical
    /// units; finite, not negative. A group's cut all it holds, as one picture: a window's go to its
    /// group.
    pub fn set_corner_radius(&mut self, node: NodeId, radius: f64) {
        self.ops.push(Op::Radius { node, radius });
    }

    /// Sets a surface's or a fill's opaque region: rectangles relative to its corner, in logical
    /// units, finite, their sides not negative, where it promises to cover what lies behind it.
    /// Past [`OPAQUE_RECTS`](crate::OPAQUE_RECTS), the smallest are dropped.
    pub fn set_opaque_region(&mut self, node: NodeId, rects: &[Rect]) {
        let start = self.opaque.len();
        self.opaque.extend_from_slice(rects);
        self.ops.push(Op::Opaque {
            node,
            rects: start..self.opaque.len(),
        });
    }

    /// Sets what a surface's or a fill's colours mean, or none for sRGB. The scene interns it in
    /// its table; past [`DESCRIPTIONS`](crate::DESCRIPTIONS) distinct ones, the node is inert.
    pub fn set_description(&mut self, node: NodeId, description: Option<&Description>) {
        let description = description.map(|description| {
            self.descriptions.push(description.clone());
            self.descriptions.len() - 1
        });
        self.ops.push(Op::Description { node, description });
    }

    /// Sets a fill's colour.
    pub fn set_colour(&mut self, node: NodeId, colour: Colour) {
        self.ops.push(Op::Colour { node, colour });
    }

    /// Orders a group's children along `axis`, or stops ordering them (`None`)
    /// ([ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
    /// The children of an ordered group are drawn in order of position along it, the last in
    /// front; the latch finds the first one visible by a binary search.
    pub fn set_axis(&mut self, node: NodeId, axis: Option<Axis>) {
        self.ops.push(Op::Axis { node, axis });
    }

    /// Sets whether a group's corner is snapped to each view's pixels: a window's group
    /// ([ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)).
    /// What lies inside it is placed relative to that corner, or to its root surface's when it
    /// holds one ([`Placement`]), so that nothing inside a window changes size or shifts against
    /// it while it moves.
    pub fn set_snaps_corner(&mut self, node: NodeId, snaps: bool) {
        self.ops.push(Op::SnapsCorner { node, snaps });
    }

    /// Sets the part of a surface's buffer it shows, in buffer pixels before the buffer's
    /// transform: finite, its corner not negative, its sides positive; or none for the whole
    /// buffer. It lies inside the buffer, as the core's protocol checks see to: past the buffer,
    /// what shows is the renderer's sampling, whose changes the scene's damage does not follow.
    pub fn set_source(&mut self, node: NodeId, source: Option<BufferSourceRect>) {
        self.ops.push(Op::Source { node, source });
    }

    /// Sets how a surface's buffer is turned onto the surface: its source rectangle, turned by
    /// it, fills the surface (the crate's documentation, *Transforms*). `Rotate90` turns the
    /// buffer a quarter counter-clockwise: its top row runs up the surface's left side.
    ///
    /// This is the inverse of what `wl_surface.set_buffer_transform` names, the transform the
    /// client applied to its content: for a client's `Rotate90` the core passes `Rotate270`, and
    /// for its `Rotate270`, `Rotate90`; a half turn and each flipped transform are their own
    /// inverse, passed as they are.
    pub fn set_buffer_transform(&mut self, node: NodeId, transform: Transform) {
        self.ops.push(Op::Transform { node, transform });
    }

    /// Sets how a surface is placed in its window: by its edges, as a Wayland window's root surface
    /// or as an X11 window's ([`Placement`]).
    pub fn set_placement(&mut self, node: NodeId, placement: Placement) {
        self.ops.push(Op::Placement { node, placement });
    }

    /// Sets the buffer a surface shows, or none, as its content of `generation`, which must be
    /// greater than the surface's last. `damage` is what changed since its last content, in buffer
    /// pixels, cut to the buffer; a buffer of another size, or the first after none, changes it
    /// whole. The scene holds a use of the buffer until it is replaced or its node destroyed; a
    /// snapshot made meanwhile holds its own.
    pub fn set_buffer(
        &mut self,
        node: NodeId,
        buffer: Option<NewBuffer>,
        generation: u64,
        damage: &[BufferRect],
    ) {
        let start = self.damage.len();
        self.damage.extend_from_slice(damage);
        self.ops.push(Op::Buffer {
            node,
            buffer,
            generation,
            damage: start..self.damage.len(),
        });
    }

    /// Marks a surface's content changed in its buffer, without a new buffer: its content of
    /// `generation`, greater than its last, changed by `damage`, in buffer pixels.
    pub fn damage_surface(&mut self, node: NodeId, generation: u64, damage: &[BufferRect]) {
        let start = self.damage.len();
        self.damage.extend_from_slice(damage);
        self.ops.push(Op::Damage {
            node,
            generation,
            damage: start..self.damage.len(),
        });
    }
}
