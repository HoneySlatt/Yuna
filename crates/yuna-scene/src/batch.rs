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

/// A buffer a surface shows: its id, named by the core, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NewBuffer {
    /// The buffer.
    pub id: BufferId,
    /// Its size in pixels, each side at least 1.
    pub size: BufferSize,
}

/// The kinds of node a batch creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NewKind {
    Group,
    Surface,
    Fill,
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
            | Op::Buffer { node, .. }
            | Op::Damage { node, .. } => node,
        }
    }
}

/// Operations applied as one between two latches
/// ([`Scene::apply`](crate::Scene::apply)): all of them, or, if one is invalid, none. The caller
/// owns it and reuses it: [`Batch::clear`] keeps its capacity.
///
/// A node is created with its position at the origin of its parent, its size empty, opacity 1, no
/// corner radius, no clip, no opaque region and no colour description; a surface with no buffer,
/// the whole buffer as its source and no transform; a fill transparent black; a group neither
/// ordered nor snapping its corner. A group's box bounds what it holds
/// ([`Scene`](crate::Scene)'s documentation): set its size.
#[derive(Debug, Default)]
pub struct Batch {
    pub(crate) ops: Vec<Op>,
    pub(crate) damage: Vec<BufferRect>,
    pub(crate) opaque: Vec<Rect>,
    pub(crate) descriptions: Vec<Description>,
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
    }

    /// Its count of operations. A refusal names an operation by its index in this order.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Whether it holds no operation.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Creates a group: a node that holds others, its children, drawn back to front. `node` is an
    /// id from [`Scene::new_node_id`](crate::Scene::new_node_id) not yet created; `parent` a group,
    /// or `None` for a root, which a view may show. In an ordered group, `z` is not used: the
    /// children are kept in order of position.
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

    fn create(&mut self, node: NodeId, parent: Option<NodeId>, z: ZOrder, kind: NewKind) {
        self.ops.push(Op::Create {
            node,
            parent,
            z,
            kind,
        });
    }

    /// Destroys a node and everything below it; their ids become stale. An id handed out and not
    /// created is given back.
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

    /// Sets a node's opacity, from 0 to 1. A group's multiplies its children's.
    pub fn set_opacity(&mut self, node: NodeId, opacity: f32) {
        self.ops.push(Op::Opacity { node, opacity });
    }

    /// Sets a node's clip, a rectangle relative to its own corner, in logical units, finite, its
    /// sides not negative; or none. What lies outside it is not drawn.
    pub fn set_clip(&mut self, node: NodeId, clip: Option<Rect>) {
        self.ops.push(Op::Clip { node, clip });
    }

    /// Sets the radius of a surface's or a fill's rounded corners, in logical units; finite, not
    /// negative.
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
    /// What lies inside it is placed by its edges relative to that corner, so that nothing inside
    /// a window changes size or shifts against it while it moves.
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
    /// it, fills the surface (the crate's documentation, *Transforms*).
    pub fn set_buffer_transform(&mut self, node: NodeId, transform: Transform) {
        self.ops.push(Op::Transform { node, transform });
    }

    /// Sets the buffer a surface shows, or none, as its content of `generation`, which must be
    /// greater than the surface's last. `damage` is what changed since its last content, in buffer
    /// pixels, cut to the buffer; a buffer of another size, or the first after none, changes it
    /// whole. The scene holds a use of the buffer until it is replaced or its node destroyed.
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
