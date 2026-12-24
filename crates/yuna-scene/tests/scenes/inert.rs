//! An inert node in the tree: it is never drawn and its operations are ignored, but the operations
//! that shape the tree apply to it as to any node (a move, a restack, a child created under it,
//! its destruction), so that the tree is always what the batches say. A batch's check takes the
//! tree as its earlier operations leave it; were a move of an inert node ignored, a later
//! operation the check accepted could destroy it silently, leave a parent naming a freed slot, or
//! close a cycle. An id handed out past a bound names no slot, but what a batch hangs under it
//! hangs there, undrawn, and goes when it is destroyed.

use yuna_scene::{
    BufferSize, DESCRIPTIONS, GROUP_DEPTH, NODES_PER_CLIENT, NewBuffer, NodeId, NodeState, Owner,
    Refusal, ZOrder,
};
use yuna_types::{BufferId, ClientId, Point, Rect, Size};

use crate::common::{Stage, description, entry_of, give_back, latch, latch_unchanged};

/// A chain of `levels` groups below the root, each the root's size; its last at depth `levels`.
fn chain(stage: &mut Stage, levels: usize) -> Vec<NodeId> {
    let mut parent = stage.root;
    let mut chain = Vec::new();
    for _ in 0..levels {
        parent = stage.group(parent, Rect::new(0.0, 0.0, 100.0, 100.0));
        chain.push(parent);
    }
    chain
}

/// Walks up from `node`: the nodes met, `node` first, or `None` if the walk does not end at a root
/// within `limit` steps.
fn path_up(stage: &Stage, node: NodeId, limit: usize) -> Option<Vec<NodeId>> {
    let mut path = vec![node];
    let mut at = node;
    for _ in 0..limit {
        match stage.scene.parent(at) {
            Some(parent) => {
                path.push(parent);
                at = parent;
            }
            None => return Some(path),
        }
    }
    None
}

/// An inert group: the first node past the depth bound, under a chain of `GROUP_DEPTH` groups.
/// Returns it and its parent, the chain's last.
fn inert_group(stage: &mut Stage) -> (NodeId, NodeId) {
    let chain = chain(stage, GROUP_DEPTH);
    let deepest = *chain.last().expect("a chain");
    let inert = stage.group(deepest, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    assert_eq!(stage.scene.node_state(inert), NodeState::Inert);
    (inert, deepest)
}

#[test]
fn an_inert_surface_moved_away_lives_on_when_its_old_parent_is_destroyed() {
    let mut stage = Stage::new();
    let view = stage.view(64, 64, 120);
    let root = stage.root;
    let old_parent = stage.group(root, Rect::new(0.0, 0.0, 64.0, 64.0));
    let new_parent = stage.group(root, Rect::new(0.0, 0.0, 64.0, 64.0));
    for index in 0..DESCRIPTIONS as u32 {
        let fill = stage.fill(root, Rect::new(0.0, 0.0, 1.0, 1.0));
        stage.batch.set_description(fill, Some(&description(index)));
    }
    // The 257th description makes the surface inert.
    let surface = stage.surface(old_parent, Rect::new(0.0, 0.0, 8.0, 8.0), 7, (8, 8));
    stage
        .batch
        .set_description(surface, Some(&description(9_999)));
    stage.apply();
    assert_eq!(stage.scene.node_state(surface), NodeState::Inert);
    let list = latch(&mut stage.scene, view, 1);
    give_back(&mut stage.scene, list);

    stage
        .batch
        .move_node(surface, Some(new_parent), ZOrder::Top);
    stage.batch.destroy(old_parent);
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(stage.scene.node_state(old_parent), NodeState::Unknown);
    assert_eq!(
        stage.scene.node_state(surface),
        NodeState::Inert,
        "moved away, it was not destroyed with its old parent"
    );
    assert_eq!(stage.scene.parent(surface), Some(new_parent));
    assert_eq!(
        stage.scene.children(new_parent).collect::<Vec<_>>(),
        [surface]
    );
    // Its later operations are accepted and ignored; it is never drawn.
    stage.batch.set_position(surface, Point { x: 1.0, y: 1.0 });
    assert_eq!(stage.try_apply(), Ok(()));
    latch_unchanged(&mut stage.scene, view);
    let fresh = stage.view(64, 64, 120);
    let list = latch(&mut stage.scene, fresh, 1);
    assert!(entry_of(&list, surface).is_none());
    give_back(&mut stage.scene, list);
}

#[test]
fn an_inert_group_moved_to_a_root_keeps_what_the_batch_creates_under_it() {
    let mut stage = Stage::new();
    let (inert, deep_parent) = inert_group(&mut stage);
    let root = stage.root;
    // One batch: the inert group to the root, its old parent destroyed, a child under it.
    let child = stage.id();
    stage.batch.move_node(inert, Some(root), ZOrder::Top);
    stage.batch.destroy(deep_parent);
    stage.batch.create_group(child, Some(inert), ZOrder::Top);
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(stage.scene.node_state(deep_parent), NodeState::Unknown);
    assert_eq!(stage.scene.node_state(inert), NodeState::Inert);
    assert_eq!(stage.scene.parent(inert), Some(root));
    assert_eq!(stage.scene.node_state(child), NodeState::Live);
    assert_eq!(stage.scene.parent(child), Some(inert));
    assert_eq!(stage.scene.children(inert).collect::<Vec<_>>(), [child]);
    // The core's picture holds: an operation on the inert group is accepted.
    stage.batch.set_position(inert, Point { x: 1.0, y: 1.0 });
    assert_eq!(stage.try_apply(), Ok(()));
    // A new node takes a freed slot: no parent names it by mistake.
    let other = stage.group(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    assert_eq!(stage.scene.parent(child), Some(inert));
    assert_eq!(stage.scene.children(other).count(), 0);
    stage.batch.move_node(other, Some(child), ZOrder::Top);
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(
        path_up(&stage, other, 8),
        Some(vec![other, child, inert, root])
    );
}

#[test]
fn a_move_of_an_inert_group_cannot_close_a_cycle() {
    let mut stage = Stage::new();
    let chain = chain(&mut stage, GROUP_DEPTH - 1);
    let root = stage.root;
    let x = stage.group(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    let y = stage.group(x, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let deep = *chain.last().expect("a chain");
    // X at depth GROUP_DEPTH, Y one deeper: X is made inert, Y stays live below it.
    stage.batch.move_node(x, Some(deep), ZOrder::Top);
    stage.apply();
    assert_eq!(stage.scene.node_state(x), NodeState::Inert);
    assert_eq!(stage.scene.node_state(y), NodeState::Live);
    // X becomes a root, then its old parent goes under Y: no cycle, as the check saw it.
    stage.batch.move_node(x, None, ZOrder::Top);
    stage.batch.move_node(deep, Some(y), ZOrder::Top);
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(stage.scene.parent(x), None);
    assert_eq!(path_up(&stage, deep, 8), Some(vec![deep, y, x]));
    // And a move that would close one now is refused.
    stage.batch.move_node(x, Some(deep), ZOrder::Top);
    assert_eq!(stage.try_apply(), Err(Refusal::Cycle { index: 0, node: x }));
}

#[test]
fn an_inert_node_is_restacked_among_its_siblings() {
    let mut stage = Stage::new();
    let root = stage.root;
    let holder = stage.group(root, Rect::new(0.0, 0.0, 64.0, 64.0));
    let mut fills = Vec::new();
    for index in 0..DESCRIPTIONS as u32 {
        let fill = stage.fill(root, Rect::new(0.0, 0.0, 1.0, 1.0));
        stage.batch.set_description(fill, Some(&description(index)));
    }
    for _ in 0..3 {
        fills.push(stage.fill(holder, Rect::new(0.0, 0.0, 8.0, 8.0)));
    }
    stage.apply();
    let front = fills[2];
    stage
        .batch
        .set_description(front, Some(&description(9_999)));
    stage.apply();
    assert_eq!(stage.scene.node_state(front), NodeState::Inert);
    stage.batch.move_node(front, Some(holder), ZOrder::At(0));
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(
        stage.scene.children(holder).collect::<Vec<_>>(),
        [front, fills[0], fills[1]],
        "restacked to the back"
    );
}

#[test]
fn an_inert_node_moved_past_the_depth_bound_is_not_reported_again() {
    let mut stage = Stage::new();
    let (inert, deepest) = inert_group(&mut stage);
    let root = stage.root;
    stage.batch.move_node(inert, Some(root), ZOrder::Top);
    stage.apply();
    stage.batch.move_node(inert, Some(deepest), ZOrder::Top);
    stage.apply();
    assert!(
        stage.effects.inert().is_empty(),
        "made inert once, reported once"
    );
    assert_eq!(stage.scene.node_state(inert), NodeState::Inert);
    assert_eq!(stage.scene.parent(inert), Some(deepest));
}

#[test]
fn a_node_created_under_an_inert_group_hangs_there_undrawn_and_goes_with_it() {
    let mut stage = Stage::new();
    let (inert, _) = inert_group(&mut stage);
    let view = stage.view(20, 20, 120);
    let root = stage.root;
    // Moved near the root, the group stays inert: what hangs under it is not drawn.
    stage.batch.move_node(inert, Some(root), ZOrder::Top);
    stage.apply();
    let fill = stage.fill(inert, Rect::new(0.0, 0.0, 5.0, 5.0));
    let surface = stage.surface(inert, Rect::new(0.0, 0.0, 5.0, 5.0), 3, (5, 5));
    stage.apply();
    assert_eq!(stage.scene.parent(fill), Some(inert));
    assert_eq!(
        stage.scene.children(inert).collect::<Vec<_>>(),
        [fill, surface]
    );
    assert_eq!(stage.scene.node_state(fill), NodeState::Live);
    let list = latch(&mut stage.scene, view, 1);
    assert!(entry_of(&list, fill).is_none() && entry_of(&list, surface).is_none());
    give_back(&mut stage.scene, list);
    assert_eq!(stage.scene.buffer_uses(BufferId(3)), 1, "the tree's use");

    // Destroyed, the inert group takes what it holds with it, and the tree's use ends.
    let before = stage.scene.client_nodes();
    stage.batch.destroy(inert);
    assert_eq!(stage.try_apply(), Ok(()));
    for node in [inert, fill, surface] {
        assert_eq!(stage.scene.node_state(node), NodeState::Unknown);
    }
    assert!(!stage.scene.children(root).any(|child| child == inert));
    assert_eq!(stage.scene.client_nodes(), before - 3);
    assert_eq!(stage.effects.released(), [BufferId(3)]);
}

#[test]
fn a_content_generation_that_does_not_grow_is_refused_for_an_inert_surface_too() {
    let mut stage = Stage::new();
    let root = stage.root;
    for index in 0..DESCRIPTIONS as u32 {
        let fill = stage.fill(root, Rect::new(0.0, 0.0, 1.0, 1.0));
        stage.batch.set_description(fill, Some(&description(index)));
    }
    let surface = stage.surface(root, Rect::new(0.0, 0.0, 8.0, 8.0), 7, (8, 8));
    stage
        .batch
        .set_description(surface, Some(&description(9_999)));
    stage.apply();
    assert_eq!(stage.scene.node_state(surface), NodeState::Inert);
    let buffer = Some(NewBuffer {
        id: BufferId(8),
        size: BufferSize {
            width: 8,
            height: 8,
        },
        bytes: 256,
    });
    // Accepted and ignored: the buffer is released at once.
    stage.batch.set_buffer(surface, buffer, 5, &[]);
    assert_eq!(stage.try_apply(), Ok(()));
    assert_eq!(stage.effects.released(), [BufferId(8)]);
    // A later batch's generation is checked against the last one given, as for any surface.
    stage.batch.damage_surface(surface, 3, &[]);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::StaleGeneration {
            index: 0,
            node: surface
        })
    );
    stage.batch.damage_surface(surface, 6, &[]);
    assert_eq!(stage.try_apply(), Ok(()));
}

// ----- Ids handed out past a bound, which name no slot -----

/// A client of its own, at its bound: every id it holds handed out and not created. Returns the
/// client and the ids it holds.
fn client_at_its_bound(stage: &mut Stage, client: u64) -> (Owner, Vec<NodeId>) {
    let owner = Owner::Client(ClientId(client));
    let held = (0..NODES_PER_CLIENT)
        .map(|_| stage.scene.new_node_id(owner))
        .collect();
    (owner, held)
}

/// A surface showing buffer `buffer`, created under `parent`, an id of `owner`'s.
fn surface_of(stage: &mut Stage, owner: Owner, parent: NodeId, buffer: u64) -> NodeId {
    let surface = stage.scene.new_node_id(owner);
    assert_eq!(stage.scene.node_state(surface), NodeState::Handed);
    stage
        .batch
        .create_surface(surface, Some(parent), ZOrder::Top);
    stage.batch.set_size(surface, Size { w: 10.0, h: 10.0 });
    stage.batch.set_buffer(
        surface,
        Some(NewBuffer {
            id: BufferId(buffer),
            size: BufferSize {
                width: 10,
                height: 10,
            },
            bytes: 400,
        }),
        1,
        &[],
    );
    surface
}

/// The reviewer's case: a window group handed out past its client's bound names no slot; a
/// subsurface handed out once the bound was relieved gets one and is created under the group.
/// Destroying the group, as the core does when the window closes, destroys the subsurface with
/// it: its buffer's use ends, and its client's count goes down.
#[test]
fn a_child_of_an_id_past_a_bound_goes_when_that_id_is_destroyed() {
    let mut stage = Stage::new();
    let (owner, held) = client_at_its_bound(&mut stage, 77);
    let window = stage.scene.new_node_id(owner);
    assert_eq!(stage.scene.node_state(window), NodeState::Inert);
    let root = stage.root;
    stage.batch.create_group(window, Some(root), ZOrder::Top);
    stage.batch.destroy(held[0]);
    stage.apply();
    let subsurface = surface_of(&mut stage, owner, window, 42);
    stage.apply();
    assert_eq!(stage.scene.parent(subsurface), Some(window));
    assert_eq!(
        stage.scene.children(window).collect::<Vec<_>>(),
        [subsurface]
    );
    assert_eq!(stage.scene.buffer_uses(BufferId(42)), 1, "the tree's use");
    let before = stage.scene.nodes_of(owner);

    stage.batch.destroy(window);
    stage.apply();
    assert_eq!(stage.scene.node_state(subsurface), NodeState::Unknown);
    assert_eq!(stage.effects.released(), [BufferId(42)]);
    assert_eq!(stage.scene.buffer_uses(BufferId(42)), 0);
    assert_eq!(stage.scene.nodes_of(owner), before - 1);
    assert_eq!(stage.scene.children(window).count(), 0);
}

/// A live surface moved under an id past a bound hangs there, undrawn; destroying that id in a
/// later batch destroys it. One moved away before keeps living.
#[test]
fn a_node_moved_under_an_id_past_a_bound_goes_when_that_id_is_destroyed() {
    let mut stage = Stage::new();
    let (owner, _) = client_at_its_bound(&mut stage, 78);
    let root = stage.root;
    let group = stage.scene.new_node_id(owner);
    stage.batch.create_group(group, Some(root), ZOrder::Top);
    let moved = surface_of(&mut stage, Owner::Yuna, root, 5);
    let kept = surface_of(&mut stage, Owner::Yuna, root, 6);
    stage.apply();
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert!(entry_of(&list, moved).is_some());
    give_back(&mut stage.scene, list);

    stage.batch.move_node(moved, Some(group), ZOrder::Top);
    stage.batch.move_node(kept, Some(group), ZOrder::Top);
    stage.apply();
    assert_eq!(stage.scene.parent(moved), Some(group));
    let list = latch(&mut stage.scene, view, 2);
    assert!(
        entry_of(&list, moved).is_none() && entry_of(&list, kept).is_none(),
        "what hangs under an id past a bound is never drawn"
    );
    give_back(&mut stage.scene, list);
    stage.batch.move_node(kept, Some(root), ZOrder::Top);
    stage.apply();
    assert_eq!(stage.scene.children(group).collect::<Vec<_>>(), [moved]);

    stage.batch.destroy(group);
    stage.apply();
    assert_eq!(stage.scene.node_state(moved), NodeState::Unknown);
    assert_eq!(stage.scene.node_state(kept), NodeState::Live);
    assert_eq!(stage.scene.parent(kept), Some(root));
    assert_eq!(stage.effects.released(), [BufferId(5)]);
}

/// Created under an id past a bound and that id destroyed in the same batch: the node goes, its
/// buffer released at the end of the batch, and the id is unknown for the rest of that batch, as
/// a destroyed node with a slot is.
#[test]
fn an_id_past_a_bound_destroyed_in_a_batch_takes_its_children_and_is_unknown_after() {
    let mut stage = Stage::new();
    let (owner, held) = client_at_its_bound(&mut stage, 79);
    let root = stage.root;
    let group = stage.scene.new_node_id(owner);
    stage.batch.destroy(held[0]);
    stage.batch.create_group(group, Some(root), ZOrder::Top);
    stage.apply();
    let child = surface_of(&mut stage, Owner::Yuna, group, 9);
    stage.batch.destroy(group);
    stage.apply();
    assert_eq!(stage.scene.node_state(child), NodeState::Unknown);
    assert_eq!(stage.effects.released(), [BufferId(9)]);

    // Its id used again after its destruction, in the same batch: refused, as a stale id is.
    let late = stage.scene.new_node_id(Owner::Yuna);
    stage.batch.destroy(group);
    stage.batch.create_fill(late, Some(group), ZOrder::Top);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::UnknownNode {
            index: 1,
            node: group
        })
    );
    assert_eq!(stage.scene.node_state(late), NodeState::Handed);
}
