//! The scene's nodes and their store: slots with generations, handed out before a batch creates
//! them, counted by owner against the bounds.

use rustc_hash::FxHashMap;
use yuna_types::{BufferRect, BufferSourceRect, ClientId, Point, Rect, Size, Transform};

use crate::batch::{Axis, BufferSize, Colour, Placement};
use crate::snapshots::Snapshot;
use crate::{
    Bound, CLIENT_NODES, GROUP_DEPTH, NODES_PER_CLIENT, NodeId, Owner, UPLOAD_HISTORY, YUNA_NODES,
};

/// What a node hangs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parent {
    /// The group at this slot.
    Slot(u32),
    /// An id handed out past a bound, which names no slot: the node hangs there, undrawn, listed
    /// in the store's record of what hangs under such ids, and goes when that id is destroyed.
    Slotless(NodeId),
}

/// A node of the tree.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) owner: Owner,
    /// What it hangs from, or none for a root.
    pub(crate) parent: Option<Parent>,
    /// Its levels below its root: 0 for a root, 1 under an id past a bound.
    pub(crate) depth: u32,
    /// Past a bound: never drawn, its operations ignored until it is destroyed, but for its moves
    /// in the tree and its content's generation.
    pub(crate) inert: bool,
    /// When it last moved in the tree, re-parented or restacked, or its group's order changed: a
    /// value of the scene's counter. The latch compares it, with its ancestors' below the view's
    /// root, against its record, since a change of order changes what is drawn where the node
    /// overlaps its neighbours. A view's root's own stamp is not compared: its own view does not
    /// show its neighbours.
    pub(crate) stamp: u64,
    pub(crate) position: Point,
    pub(crate) size: Size,
    pub(crate) opacity: f32,
    pub(crate) clip: Option<Rect>,
    /// Whether its corner is snapped to each view's pixels: a window's group, a snapshot of one, a
    /// preview.
    pub(crate) snaps_corner: bool,
    /// What views' filters and the lock read of it, none at its creation.
    pub(crate) marks: Marks,
    pub(crate) kind: Kind,
}

/// A node's marks, each covering everything it holds: a set of bits, so that the walk tests a
/// node against what its view's filter acts on in one comparison.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Marks(u8);

impl Marks {
    /// None.
    pub(crate) const NONE: Marks = Marks(0);
    /// Never captured: a capture that blanks such nodes draws an opaque black fill in its place.
    pub(crate) const NEVER_CAPTURED: Marks = Marks(1);
    /// A cursor or a drag icon: a capture without cursors draws nothing of it.
    pub(crate) const CURSOR: Marks = Marks(1 << 1);
    /// Shown while the scene is locked: Yuna's own nodes alone.
    pub(crate) const SHOWN_LOCKED: Marks = Marks(1 << 2);

    /// Whether it holds any of `marks`.
    pub(crate) fn any(self, marks: Marks) -> bool {
        self.0 & marks.0 != 0
    }

    /// It with `mark` given or taken away.
    pub(crate) fn with(self, mark: Marks, on: bool) -> Marks {
        if on {
            Marks(self.0 | mark.0)
        } else {
            Marks(self.0 & !mark.0)
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Kind {
    Group(Group),
    Surface(Surface),
    Fill(Fill),
    /// What a window drew, frozen; none once inert.
    Snapshot(Option<Box<Snapshot>>),
    /// The group it draws again, which may be gone since.
    Preview(NodeId),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Group {
    /// Its children's slots, back to front; in an ordered group, by position along its axis.
    pub(crate) children: Children,
    pub(crate) axis: Option<Axis>,
    /// The radius of its box's rounded corners, in logical units.
    pub(crate) radius: f64,
    /// The slot of its child marked as a window's root surface ([`Placement::Root`]), whose
    /// corner its children are placed from; kept by every change of its children or of a
    /// child's placement, so that the latch reads it without looking for it.
    pub(crate) root: Option<u32>,
    /// In an ordered group, at least the largest length of a child along its axis: what the
    /// binary search reaches back by. Raised at once; lowered when the last child that long
    /// shrinks or leaves, found again then from every child.
    pub(crate) longest: f64,
    /// In an ordered group, how many children are `longest` long: a strip's columns are often
    /// all as wide, and one of them leaving then reads none of the others.
    pub(crate) at_longest: u32,
}

/// What surfaces and fills share: the properties of what is drawn.
#[derive(Debug, Clone, Default)]
pub(crate) struct Drawing {
    pub(crate) radius: f64,
    /// Rectangles relative to its corner, at most `OPAQUE_RECTS`.
    pub(crate) opaque: Vec<Rect>,
    /// Counts the changes of the part of its box that `opaque` covers, wrapping: the latch tells
    /// by it that the region changed, without comparing the rectangles.
    pub(crate) opaque_revision: u32,
    /// Its colour description's index in the scene's table.
    pub(crate) description: Option<u16>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Surface {
    pub(crate) drawing: Drawing,
    pub(crate) buffer: Option<ShownBuffer>,
    /// The generation of its content: 0 before its first.
    pub(crate) generation: u64,
    pub(crate) source: Option<BufferSourceRect>,
    pub(crate) transform: Transform,
    pub(crate) placement: Placement,
    pub(crate) history: UploadHistory,
}

/// The buffer a surface shows: its slot in the scene's table of buffers, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShownBuffer {
    pub(crate) slot: u32,
    pub(crate) size: BufferSize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Fill {
    pub(crate) drawing: Drawing,
    pub(crate) colour: Colour,
}

impl Node {
    /// The slot of the group it hangs from, if it hangs from one.
    pub(crate) fn parent_slot(&self) -> Option<u32> {
        match self.parent {
            Some(Parent::Slot(slot)) => Some(slot),
            _ => None,
        }
    }
}

impl Kind {
    pub(crate) fn drawing(&self) -> Option<&Drawing> {
        match self {
            Kind::Surface(surface) => Some(&surface.drawing),
            Kind::Fill(fill) => Some(&fill.drawing),
            Kind::Group(_) | Kind::Snapshot(_) | Kind::Preview(_) => None,
        }
    }

    pub(crate) fn drawing_mut(&mut self) -> Option<&mut Drawing> {
        match self {
            Kind::Surface(surface) => Some(&mut surface.drawing),
            Kind::Fill(fill) => Some(&mut fill.drawing),
            Kind::Group(_) | Kind::Snapshot(_) | Kind::Preview(_) => None,
        }
    }

    /// The slot of the buffer it shows, if it is a surface that shows one.
    pub(crate) fn buffer_slot(&self) -> Option<u32> {
        match self {
            Kind::Surface(surface) => surface.buffer.map(|shown| shown.slot),
            _ => None,
        }
    }

    pub(crate) fn group(&self) -> Option<&Group> {
        match self {
            Kind::Group(group) => Some(group),
            _ => None,
        }
    }

    pub(crate) fn group_mut(&mut self) -> Option<&mut Group> {
        match self {
            Kind::Group(group) => Some(group),
            _ => None,
        }
    }
}

/// The children a chunk of [`Children`] holds at most: 128 slots, half a KiB, moved at most when
/// one is put in or taken out.
const CHUNK: usize = 128;

/// A group's children, back to front, in chunks of at most [`CHUNK`] and none empty. Putting a
/// child in or taking one out moves the rest of its chunk alone, and finding its chunk reads the
/// chunks' lengths: a strip of 10,000 columns moves at most 128 slots and reads 80 to 160
/// lengths, where one vector of them moved every slot after the child.
#[derive(Debug, Clone, Default)]
pub(crate) struct Children {
    chunks: Vec<Vec<u32>>,
    len: usize,
}

impl Children {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Back to front.
    pub(crate) fn iter(&self) -> std::iter::Flatten<std::slice::Iter<'_, Vec<u32>>> {
        self.chunks.iter().flatten()
    }

    /// The children from `start` to `end`, not included; none if `end` is not past `start`.
    pub(crate) fn range(&self, start: usize, end: usize) -> impl DoubleEndedIterator<Item = &u32> {
        let end = end.min(self.len);
        let (first, from) = self.locate(start);
        let (last, to) = self.locate(end);
        let chunks = if start < end {
            self.chunks.get(first..=last).unwrap_or(&[])
        } else {
            &[]
        };
        chunks.iter().enumerate().flat_map(move |(at, chunk)| {
            let low = if at == 0 { from } else { 0 };
            let high = if first + at == last { to } else { chunk.len() };
            chunk.get(low..high).unwrap_or(&[]).iter()
        })
    }

    /// The first index at which `before` is false, the children being partitioned by it: all
    /// for which it holds come first.
    pub(crate) fn partition_point(&self, mut before: impl FnMut(&u32) -> bool) -> usize {
        let chunk = self
            .chunks
            .partition_point(|chunk| chunk.last().is_some_and(&mut before));
        let skipped: usize = self.chunks.iter().take(chunk).map(Vec::len).sum();
        skipped
            + self
                .chunks
                .get(chunk)
                .map_or(0, |held| held.partition_point(before))
    }

    /// The index of `child`, if it is among them.
    pub(crate) fn position(&self, child: u32) -> Option<usize> {
        self.iter().position(|&held| held == child)
    }

    /// Puts `child` in front.
    pub(crate) fn push(&mut self, child: u32) {
        self.insert(self.len, child);
    }

    /// Puts `child` at `index`, or in front if `index` is past them.
    pub(crate) fn insert(&mut self, index: usize, child: u32) {
        let (chunk, offset) = self.locate(index.min(self.len));
        let Some(held) = self.chunks.get_mut(chunk) else {
            self.chunks.push(vec![child]);
            self.len += 1;
            return;
        };
        held.insert(offset.min(held.len()), child);
        self.len += 1;
        if held.len() > CHUNK {
            let half = held.split_off(held.len() / 2);
            self.chunks.insert(chunk + 1, half);
        }
    }

    /// Takes out the child at `index`, if there is one.
    pub(crate) fn remove(&mut self, index: usize) -> Option<u32> {
        if index >= self.len {
            return None;
        }
        let (chunk, offset) = self.locate(index);
        let held = self.chunks.get_mut(chunk)?;
        let child = (offset < held.len()).then(|| held.remove(offset))?;
        self.len -= 1;
        let left = held.len();
        if left == 0 {
            self.chunks.remove(chunk);
        } else if left < CHUNK / 4
            && self
                .chunks
                .get(chunk + 1)
                .is_some_and(|next| left + next.len() <= CHUNK)
        {
            // A small chunk takes in the next when both fit one, so that the chunks stay few.
            let next = self.chunks.remove(chunk + 1);
            if let Some(held) = self.chunks.get_mut(chunk) {
                held.extend_from_slice(&next);
            }
        }
        Some(child)
    }

    /// Orders them by `compare`, stably.
    pub(crate) fn sort_by(&mut self, compare: impl FnMut(&u32, &u32) -> std::cmp::Ordering) {
        let mut all: Vec<u32> = self.iter().copied().collect();
        all.sort_by(compare);
        self.chunks = all.chunks(CHUNK / 2).map(<[u32]>::to_vec).collect();
    }

    /// The chunk and the offset in it of `index`; past the last child, the end of the last chunk.
    fn locate(&self, index: usize) -> (usize, usize) {
        let mut before = 0;
        for (chunk, held) in self.chunks.iter().enumerate() {
            if index < before + held.len() {
                return (chunk, index - before);
            }
            before += held.len();
        }
        let last = self.chunks.len().saturating_sub(1);
        (last, self.chunks.last().map_or(0, Vec::len))
    }
}

impl<'a> IntoIterator for &'a Children {
    type Item = &'a u32;
    type IntoIter = std::iter::Flatten<std::slice::Iter<'a, Vec<u32>>>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Group {
    /// Counts a child `length` long along its axis in `longest`.
    pub(crate) fn count_length(&mut self, length: f64) {
        if length > self.longest {
            self.longest = length;
            self.at_longest = 1;
        } else if length == self.longest {
            self.at_longest = self.at_longest.saturating_add(1);
        }
    }

    /// Uncounts a child `length` long: whether it was the last that long, so that `longest` is
    /// to be found again.
    pub(crate) fn uncount_length(&mut self, length: f64) -> bool {
        if length == self.longest && self.at_longest > 0 {
            self.at_longest -= 1;
            self.at_longest == 0
        } else {
            false
        }
    }
}

impl Node {
    /// Its position along `axis`: where it starts in an ordered group.
    pub(crate) fn lead(&self, axis: Axis) -> f64 {
        match axis {
            Axis::Horizontal => self.position.x,
            Axis::Vertical => self.position.y,
        }
    }

    /// Its length along `axis`.
    pub(crate) fn length(&self, axis: Axis) -> f64 {
        match axis {
            Axis::Horizontal => self.size.w,
            Axis::Vertical => self.size.h,
        }
    }
}

/// A surface's content changes, newest last, a box each: what changed from one generation to the
/// next, so that a renderer whose texture holds an older one uploads only what changed since.
#[derive(Debug, Clone, Default)]
pub(crate) struct UploadHistory {
    steps: Vec<HistoryStep>,
}

/// One content change: from generation `from` to `to`, what changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HistoryStep {
    pub(crate) from: u64,
    pub(crate) to: u64,
    pub(crate) changed: Changed,
}

/// What one content change changed of a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Changed {
    /// Nothing: a commit with no damage.
    Nothing,
    /// This box, in buffer pixels, not empty.
    Rect(BufferRect),
    /// The whole buffer: a buffer of another size, or the first after none.
    Whole,
}

impl UploadHistory {
    /// Records a change, dropping the oldest past `UPLOAD_HISTORY`.
    pub(crate) fn push(&mut self, step: HistoryStep) {
        if self.steps.len() == UPLOAD_HISTORY {
            self.steps.remove(0);
        }
        self.steps.push(step);
    }

    pub(crate) fn steps(&self) -> &[HistoryStep] {
        &self.steps
    }
}

/// What changed from generation `since` to `now`, by the history `steps`, oldest first: `Some`
/// with the box of what changed (`None` inside for nothing), or `None` when the history does not
/// reach back to `since`, or a step changed the whole buffer.
pub(crate) fn changed_since(
    steps: &[HistoryStep],
    since: u64,
    now: u64,
) -> Option<Option<BufferRect>> {
    if since == now {
        return Some(None);
    }
    let mut changed: Option<BufferRect> = None;
    for step in steps.iter().rev() {
        if step.to <= since {
            break;
        }
        match step.changed {
            Changed::Whole => return None,
            Changed::Nothing => {}
            Changed::Rect(rect) => {
                changed = Some(match changed {
                    None => rect,
                    Some(held) => bounding_buffer_rect(held, rect),
                });
            }
        }
        if step.from == since {
            return Some(changed);
        }
    }
    None
}

/// The box of `rects`, cut to a buffer of `width` by `height`: what one commit's damage changed.
pub(crate) fn damage_box(rects: &[BufferRect], width: u32, height: u32) -> Changed {
    let mut changed: Option<BufferRect> = None;
    for rect in rects {
        let x0 = rect.x.min(width);
        let y0 = rect.y.min(height);
        let x1 = u32::try_from((u64::from(rect.x) + u64::from(rect.width)).min(u64::from(width)))
            .unwrap_or(width);
        let y1 = u32::try_from((u64::from(rect.y) + u64::from(rect.height)).min(u64::from(height)))
            .unwrap_or(height);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let cut = BufferRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        changed = Some(match changed {
            None => cut,
            Some(held) => bounding_buffer_rect(held, cut),
        });
    }
    changed.map_or(Changed::Nothing, Changed::Rect)
}

fn bounding_buffer_rect(a: BufferRect, b: BufferRect) -> BufferRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (u64::from(a.x) + u64::from(a.width)).max(u64::from(b.x) + u64::from(b.width));
    let y1 = (u64::from(a.y) + u64::from(a.height)).max(u64::from(b.y) + u64::from(b.height));
    BufferRect {
        x: x0,
        y: y0,
        width: u32::try_from(x1 - u64::from(x0)).unwrap_or(u32::MAX),
        height: u32::try_from(y1 - u64::from(y0)).unwrap_or(u32::MAX),
    }
}

/// A slot of the store.
#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub(crate) generation: u32,
    pub(crate) state: SlotState,
}

#[derive(Debug, Clone)]
pub(crate) enum SlotState {
    Free,
    /// Its generation reached its end: never handed out again, so that no stale id names it.
    Retired,
    /// Handed out, not created yet.
    Handed(Owner),
    Created(Box<Node>),
}

/// The slots, their free list and the counts by owner.
#[derive(Debug, Default)]
pub(crate) struct NodeStore {
    pub(crate) slots: Vec<Slot>,
    free: Vec<u32>,
    client_total: usize,
    yuna_total: usize,
    per_client: FxHashMap<ClientId, usize>,
    /// Numbers the ids handed out past a bound.
    slotless_sequence: u32,
    /// The slots of the nodes hung under each id handed out past a bound, in no order: what
    /// destroying that id destroys. A node is in one list at most, and an empty list goes, so
    /// that it holds at most as many slots as there are nodes.
    hung: FxHashMap<NodeId, Vec<u32>>,
}

impl NodeStore {
    /// A new id for a node of `owner`: a slot, counted against the bounds, or, past one, an id that
    /// names no slot, inert for its life.
    pub(crate) fn hand_out(&mut self, owner: Owner) -> NodeId {
        let past = match owner {
            Owner::Yuna => (self.yuna_total >= YUNA_NODES).then_some(Bound::YunaNodes),
            Owner::Client(client) => {
                if self.client_total >= CLIENT_NODES {
                    Some(Bound::ClientNodes)
                } else if self.per_client.get(&client).copied().unwrap_or(0) >= NODES_PER_CLIENT {
                    Some(Bound::NodesPerClient)
                } else {
                    None
                }
            }
        };
        if let Some(bound) = past {
            return self.slotless_id(bound);
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                // Live slots are at most CLIENT_NODES + YUNA_NODES and retired ones are added one
                // per 2^32 reuses of a slot, so the count fits a u32 for any real run.
                let slot = u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
                self.slots.push(Slot {
                    generation: 0,
                    state: SlotState::Free,
                });
                slot
            }
        };
        let Some(entry) = self.slots.get_mut(slot as usize) else {
            return self.slotless_id(Bound::ClientNodes);
        };
        entry.state = SlotState::Handed(owner);
        let generation = entry.generation;
        self.count(owner, true);
        NodeId { slot, generation }
    }

    fn count(&mut self, owner: Owner, up: bool) {
        match owner {
            Owner::Yuna => {
                self.yuna_total = if up {
                    self.yuna_total + 1
                } else {
                    self.yuna_total.saturating_sub(1)
                };
            }
            Owner::Client(client) => {
                if up {
                    self.client_total += 1;
                    *self.per_client.entry(client).or_insert(0) += 1;
                } else {
                    self.client_total = self.client_total.saturating_sub(1);
                    if let Some(count) = self.per_client.get_mut(&client) {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            self.per_client.remove(&client);
                        }
                    }
                }
            }
        }
    }

    /// The slot `id` names, if its generation matches.
    pub(crate) fn slot(&self, id: NodeId) -> Option<&Slot> {
        self.slots
            .get(id.index()?)
            .filter(|slot| slot.generation == id.generation)
    }

    /// The node `id` names, if created.
    pub(crate) fn node(&self, id: NodeId) -> Option<&Node> {
        match &self.slot(id)?.state {
            SlotState::Created(node) => Some(node),
            _ => None,
        }
    }

    /// The node at `slot`, if created.
    pub(crate) fn at(&self, slot: u32) -> Option<&Node> {
        match &self.slots.get(slot as usize)?.state {
            SlotState::Created(node) => Some(node),
            _ => None,
        }
    }

    pub(crate) fn at_mut(&mut self, slot: u32) -> Option<&mut Node> {
        match &mut self.slots.get_mut(slot as usize)?.state {
            SlotState::Created(node) => Some(node),
            _ => None,
        }
    }

    /// What a view rooted at the node `id`, a preview or a snapshot of it reads of the groups above
    /// it: the union of their marks, each covering what it holds; or none when no output could
    /// draw the node, so that these draw nothing either. An output draws nothing under an inert
    /// node, nor under an id handed out past a bound, nor deeper than [`GROUP_DEPTH`] levels,
    /// which only a node under an inert one reaches. It reads at most `GROUP_DEPTH` ancestors.
    pub(crate) fn above(&self, id: NodeId) -> Option<Marks> {
        let mut marks = Marks::NONE;
        let mut parent = self.node(id)?.parent;
        for _ in 0..GROUP_DEPTH {
            let slot = match parent {
                None => return Some(marks),
                Some(Parent::Slot(slot)) => slot,
                Some(Parent::Slotless(_)) => return None,
            };
            let node = self.at(slot)?;
            if node.inert {
                return None;
            }
            marks = marks.with(node.marks, true);
            parent = node.parent;
        }
        None
    }

    /// The id of the node at `slot`.
    pub(crate) fn id_at(&self, slot: u32) -> NodeId {
        NodeId {
            slot,
            generation: self.slots.get(slot as usize).map_or(0, |s| s.generation),
        }
    }

    /// Makes the handed-out slot of `id` a node.
    pub(crate) fn create(&mut self, id: NodeId, node: Node) {
        if let Some(index) = id.index()
            && let Some(slot) = self.slots.get_mut(index)
            && slot.generation == id.generation
            && matches!(slot.state, SlotState::Handed(_))
        {
            slot.state = SlotState::Created(Box::new(node));
        }
    }

    /// Frees `slot`, handed out or created, uncounting its owner. Its generation moves on, so that
    /// its ids are stale; a slot whose generation reached its end is retired.
    pub(crate) fn free(&mut self, slot: u32) {
        let Some(entry) = self.slots.get_mut(slot as usize) else {
            return;
        };
        let owner = match &entry.state {
            SlotState::Handed(owner) => *owner,
            SlotState::Created(node) => node.owner,
            SlotState::Free | SlotState::Retired => return,
        };
        if entry.generation == u32::MAX {
            entry.state = SlotState::Retired;
        } else {
            entry.generation += 1;
            entry.state = SlotState::Free;
            self.free.push(slot);
        }
        self.count(owner, false);
    }

    /// A new id past `bound`, naming no slot. Its number wraps after 2^32 such ids; one that still
    /// has nodes hung under it is skipped, so that no id names another's nodes. The skip ends:
    /// the ids with nodes under them are no more than the nodes.
    fn slotless_id(&mut self, bound: Bound) -> NodeId {
        loop {
            self.slotless_sequence = self.slotless_sequence.wrapping_add(1);
            let id = NodeId::slotless(bound, self.slotless_sequence);
            if !self.hung.contains_key(&id) {
                return id;
            }
        }
    }

    /// Records the node at `child` as hung under `parent`, an id past a bound.
    pub(crate) fn hang(&mut self, parent: NodeId, child: u32) {
        self.hung.entry(parent).or_default().push(child);
    }

    /// Takes the node at `child` out of what hangs under `parent`: it reads that list, which a
    /// client fills at most to its bound.
    pub(crate) fn unhang(&mut self, parent: NodeId, child: u32) {
        let Some(children) = self.hung.get_mut(&parent) else {
            return;
        };
        if let Some(at) = children.iter().position(|&held| held == child) {
            children.swap_remove(at);
        }
        if children.is_empty() {
            self.hung.remove(&parent);
        }
    }

    /// Takes out everything hung under `parent`, an id past a bound being destroyed.
    pub(crate) fn take_hung(&mut self, parent: NodeId) -> Vec<u32> {
        self.hung.remove(&parent).unwrap_or_default()
    }

    /// The slots of what hangs under `parent`, an id past a bound.
    pub(crate) fn hung(&self, parent: NodeId) -> &[u32] {
        self.hung.get(&parent).map_or(&[], Vec::as_slice)
    }

    /// Every id past a bound with what hangs under it, for the tests of the store's invariants.
    #[cfg(test)]
    pub(crate) fn all_hung(&self) -> impl Iterator<Item = (&NodeId, &Vec<u32>)> {
        self.hung.iter()
    }

    /// The nodes handed out or created for `owner`.
    pub(crate) fn count_of(&self, owner: Owner) -> usize {
        match owner {
            Owner::Yuna => self.yuna_total,
            Owner::Client(client) => self.per_client.get(&client).copied().unwrap_or(0),
        }
    }

    /// The nodes handed out or created for every client.
    pub(crate) fn client_total(&self) -> usize {
        self.client_total
    }
}

/// A node as a batch creates it.
pub(crate) fn new_node(
    owner: Owner,
    parent: Option<Parent>,
    depth: u32,
    stamp: u64,
    kind: Kind,
) -> Node {
    Node {
        owner,
        parent,
        depth,
        inert: false,
        stamp,
        position: Point::default(),
        size: Size::default(),
        opacity: 1.0,
        clip: None,
        snaps_corner: false,
        marks: Marks::NONE,
        kind,
    }
}

/// The empty surface a batch creates.
pub(crate) fn new_surface() -> Surface {
    Surface {
        drawing: Drawing::default(),
        buffer: None,
        generation: 0,
        source: None,
        transform: Transform::Normal,
        placement: Placement::Edges,
        history: UploadHistory::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_past_a_bound_never_takes_the_number_of_one_with_nodes_under_it() {
        let mut store = NodeStore {
            slotless_sequence: u32::MAX - 1,
            ..NodeStore::default()
        };
        let held = store.slotless_id(Bound::ClientNodes);
        store.hang(held, 0);
        // 2^32 ids later the sequence is back where it was: the number with nodes under it is
        // skipped, the next one given.
        store.slotless_sequence = u32::MAX - 1;
        let next = store.slotless_id(Bound::ClientNodes);
        assert_ne!(next, held);
        assert_eq!(next, NodeId::slotless(Bound::ClientNodes, 0));
        // A number no node hangs under is given again.
        store.slotless_sequence = u32::MAX - 1;
        assert_eq!(
            store.slotless_id(Bound::YunaNodes),
            NodeId::slotless(Bound::YunaNodes, u32::MAX)
        );
    }

    fn step(from: u64, to: u64, x: u32) -> HistoryStep {
        HistoryStep {
            from,
            to,
            changed: Changed::Rect(BufferRect {
                x,
                y: 0,
                width: 1,
                height: 1,
            }),
        }
    }

    #[test]
    fn the_upload_history_says_what_changed_since_a_generation_it_reaches() {
        let steps = [step(0, 3, 10), step(3, 5, 20), step(5, 9, 30)];
        let since_three = changed_since(&steps, 3, 9).expect("reached");
        assert_eq!(
            since_three,
            Some(BufferRect {
                x: 20,
                y: 0,
                width: 11,
                height: 1
            })
        );
        assert_eq!(changed_since(&steps, 9, 9), Some(None));
        // A generation the scene never held, and one older than the history: whole.
        assert_eq!(changed_since(&steps, 4, 9), None);
        assert_eq!(changed_since(&[step(5, 9, 0)], 3, 9), None);
        let whole = HistoryStep {
            from: 9,
            to: 11,
            changed: Changed::Whole,
        };
        assert_eq!(changed_since(&[step(5, 9, 0), whole], 5, 11), None);
        let nothing = HistoryStep {
            from: 9,
            to: 11,
            changed: Changed::Nothing,
        };
        assert_eq!(
            changed_since(&[step(5, 9, 0), nothing], 9, 11),
            Some(None),
            "a commit without damage changed nothing"
        );
    }

    #[test]
    fn a_commits_damage_is_cut_to_its_buffer_and_boxed() {
        let rect = |x, y, width, height| BufferRect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            damage_box(&[rect(2, 2, 3, 3), rect(90, 1, 100, 1)], 100, 50),
            Changed::Rect(rect(2, 1, 98, 4))
        );
        assert_eq!(damage_box(&[rect(200, 0, 5, 5)], 100, 50), Changed::Nothing);
        assert_eq!(damage_box(&[], 100, 50), Changed::Nothing);
        assert_eq!(
            damage_box(&[rect(u32::MAX, 0, u32::MAX, 1)], 100, 50),
            Changed::Nothing
        );
    }

    #[test]
    fn chunked_children_hold_what_one_vector_would() {
        // Random insertions and removals, a vector as the model, across many chunks' splits and
        // joins; the values kept sorted half the time, so that the partition point is checked.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        for sorted in [false, true] {
            let mut children = Children::default();
            let mut model: Vec<u32> = Vec::new();
            for step in 0..6_000u32 {
                // Grows to some 2,000, then shrinks by half.
                let grow = if step < 4_000 { 3 } else { 1 };
                if model.is_empty() || next(4) < grow {
                    let value = next(1_000) as u32;
                    let at = if sorted {
                        model.partition_point(|&held| held <= value)
                    } else {
                        next(model.len() + 2)
                    };
                    model.insert(at.min(model.len()), value);
                    children.insert(at, value);
                } else {
                    let at = next(model.len());
                    assert_eq!(children.remove(at), Some(model.remove(at)));
                }
                assert_eq!(children.len(), model.len());
                if step % 97 == 0 {
                    assert!(children.iter().copied().eq(model.iter().copied()));
                    assert!(
                        children
                            .iter()
                            .rev()
                            .copied()
                            .eq(model.iter().rev().copied())
                    );
                    let (start, end) = (next(model.len() + 1), next(model.len() + 1));
                    let expected = model.get(start..end).unwrap_or(&[]);
                    assert!(
                        children
                            .range(start, end)
                            .copied()
                            .eq(expected.iter().copied())
                    );
                    assert!(
                        children
                            .range(start, end)
                            .rev()
                            .copied()
                            .eq(expected.iter().rev().copied())
                    );
                    if sorted {
                        let bound = next(1_001) as u32;
                        assert_eq!(
                            children.partition_point(|&held| held < bound),
                            model.partition_point(|&held| held < bound)
                        );
                    }
                    if let Some(&value) = model.get(next(model.len().max(1))) {
                        assert_eq!(
                            children.position(value),
                            model.iter().position(|&held| held == value)
                        );
                    }
                }
            }
            assert!(children.chunks.iter().all(|chunk| !chunk.is_empty()));
            assert!(children.chunks.iter().all(|chunk| chunk.len() <= CHUNK));
            while !model.is_empty() {
                let at = next(model.len());
                assert_eq!(children.remove(at), Some(model.remove(at)));
            }
            assert!(children.chunks.is_empty(), "no empty chunk is kept");
            assert_eq!(children.remove(0), None);
        }
    }

    #[test]
    fn chunked_children_sort_and_stay_chunked() {
        let mut children = Children::default();
        for value in (0..1_000u32).rev() {
            children.push(value);
        }
        assert!(children.chunks.len() > 1);
        assert!(children.chunks.iter().all(|chunk| chunk.len() <= CHUNK));
        children.sort_by(|a, b| a.cmp(b));
        assert!(children.iter().copied().eq(0..1_000));
        assert_eq!(children.len(), 1_000);
        assert!(children.chunks.iter().all(|chunk| !chunk.is_empty()));
    }

    #[test]
    fn a_full_history_drops_its_oldest_change() {
        let mut history = UploadHistory::default();
        for generation in 1..=(UPLOAD_HISTORY as u64 + 1) {
            history.push(step(generation - 1, generation, 0));
        }
        assert_eq!(history.steps().len(), UPLOAD_HISTORY);
        assert_eq!(history.steps()[0].from, 1);
        assert_eq!(changed_since(history.steps(), 0, 9), None);
        assert!(changed_since(history.steps(), 1, 9).is_some());
    }
}
