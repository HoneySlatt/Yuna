//! Snapshots (ADR-0198, ADR-0202): each of their bounds, on both sides; each way what they hold is
//! released; and what they keep of their window: its place exactly at scales 1, 1.25 and 1.5, its
//! content, its marks. The property tests of `rasteriser` and `release` judge them among random
//! batches.

use yuna_scene::{
    Bound, Content, Filter, GROUP_DEPTH, NODES_PER_CLIENT, NewBuffer, NodeId, NodeState, Owner,
    Refusal, SNAPSHOT_CLIENT_SHARE, SNAPSHOT_NODES, SNAPSHOTS, SNAPSHOTS_PER_CLIENT, SnapshotLoad,
    Through, Upload, ZOrder, snapshot_budget,
};
use yuna_types::{BufferId, BufferRect, ClientId, Point, Rect, Size, Transform};

use crate::common::{
    self, Stage, Window, capture_filter, damage_rects, description, entries_direct,
    entries_through, entry_of, give_back, latch, latch_and_return, latch_unchanged, look, pixels,
    view_with,
};

/// Client `number`.
fn client(number: u64) -> Owner {
    Owner::Client(ClientId(number))
}

/// Writes a snapshot of `window`, owned by `owner`, at the window's `place` under the root.
fn snapshot_of(stage: &mut Stage, owner: Owner, window: NodeId, place: Rect) -> NodeId {
    let node = stage.scene.new_node_id(owner);
    let root = stage.root;
    stage
        .batch
        .create_snapshot(node, Some(root), ZOrder::Top, window);
    stage.place(node, place);
    node
}

const PLACE: Rect = Rect::new(0.0, 0.0, 4.0, 4.0);

/// A group under the root holding one surface that shows `buffer` of `bytes` bytes.
fn window_of(stage: &mut Stage, buffer: u64, bytes: u64) -> (NodeId, NodeId) {
    let root = stage.root;
    let group = stage.group(root, PLACE);
    let surface = stage.id();
    let batch = &mut stage.batch;
    batch.create_surface(surface, Some(group), ZOrder::Top);
    batch.set_buffer(surface, Some(buffer_of(buffer, bytes)), 1, &[]);
    stage.place(surface, PLACE);
    (group, surface)
}

/// Buffer `id`, 4 by 4 pixels, of `bytes` bytes.
fn buffer_of(id: u64, bytes: u64) -> NewBuffer {
    NewBuffer {
        id: BufferId(id),
        size: yuna_scene::BufferSize {
            width: 4,
            height: 4,
        },
        bytes,
    }
}

/// Applies the batch, and gives the bounds it made nodes inert past.
fn bounds_passed(stage: &mut Stage) -> Vec<Bound> {
    stage.apply();
    let passed = stage.effects.inert();
    passed.iter().map(|inert| inert.bound).collect()
}

/// The bytes `owner`'s snapshots hold.
fn bytes_of(stage: &Stage, owner: Owner) -> u64 {
    stage.scene.snapshots_of(owner).bytes
}

// ----- The bounds -----

#[test]
fn the_budget_is_eight_screens_of_the_outputs_pixels() {
    assert_eq!(snapshot_budget(3_840 * 2_160), 8 * 3_840 * 2_160 * 4);
    assert_eq!(snapshot_budget(3_840 * 2_160) >> 20, 253, "MiB at 4K");
    assert_eq!(snapshot_budget(1_600 * 900) >> 20, 43, "at the lowest tier");
    assert_eq!(snapshot_budget(0), 0);
    assert_eq!(snapshot_budget(u64::MAX), u64::MAX);
}

#[test]
fn a_client_holds_256_snapshots_the_clients_1024_and_yuna_its_own_1024_apart() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = stage.group(root, PLACE);
    let mut last = window;
    for number in 0..(SNAPSHOTS / SNAPSHOTS_PER_CLIENT) as u64 {
        for _ in 0..SNAPSHOTS_PER_CLIENT {
            last = snapshot_of(&mut stage, client(number), window, PLACE);
        }
        assert_eq!(bounds_passed(&mut stage), []);
        // One more of the same client is past its own bound, whatever the others hold; the last
        // client's is past the clients' together too, which is told first.
        let past = snapshot_of(&mut stage, client(number), window, PLACE);
        let full = stage.scene.client_snapshots().snapshots == SNAPSHOTS;
        let bound = if full {
            Bound::Snapshots
        } else {
            Bound::SnapshotsPerClient
        };
        assert_eq!(bounds_passed(&mut stage), [bound]);
        assert_eq!(stage.scene.node_state(past), NodeState::Inert);
        let held = stage.scene.snapshots_of(client(number)).snapshots;
        assert_eq!(held, SNAPSHOTS_PER_CLIENT);
    }
    // Another client is past the bound of all; Yuna is not, up to its own.
    snapshot_of(&mut stage, client(99), window, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::Snapshots]);
    for _ in 0..SNAPSHOTS {
        snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    }
    assert_eq!(bounds_passed(&mut stage), []);
    snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::Snapshots]);
    // One ended leaves its place, to any client.
    stage.batch.destroy(last);
    snapshot_of(&mut stage, client(99), window, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
    assert_eq!(stage.scene.client_snapshots().snapshots, SNAPSHOTS);
}

#[test]
fn the_clients_snapshots_freeze_65536_nodes_together_and_yunas_as_many_apart() {
    let mut stage = Stage::new();
    let root = stage.root;
    // 4,096 nodes: the group and what it holds. Sixteen snapshots of it reach the bound exactly.
    let window = stage.group(root, PLACE);
    for _ in 0..4_095 {
        stage.fill(window, PLACE);
    }
    stage.apply();
    for number in 0..16 {
        snapshot_of(&mut stage, client(number), window, PLACE);
    }
    assert_eq!(bounds_passed(&mut stage), []);
    assert_eq!(stage.scene.client_snapshots().nodes, SNAPSHOT_NODES);
    // Past it, even one node is too many.
    let empty = stage.group(root, PLACE);
    let past = snapshot_of(&mut stage, client(1), empty, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotNodes]);
    assert_eq!(stage.scene.node_state(past), NodeState::Inert);
    assert_eq!(stage.scene.client_snapshots().nodes, SNAPSHOT_NODES);
    // Yuna's are counted apart.
    for _ in 0..16 {
        snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    }
    assert_eq!(bounds_passed(&mut stage), []);
    snapshot_of(&mut stage, Owner::Yuna, empty, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotNodes]);
}

#[test]
fn a_client_references_a_quarter_of_the_budget_the_clients_all_of_it_and_yuna_its_own_apart() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(400);
    assert_eq!(SNAPSHOT_CLIENT_SHARE, 4);
    let mut windows = Vec::new();
    for buffer in 1..=5 {
        windows.push(window_of(&mut stage, buffer, 100).0);
    }
    let (byte, _) = window_of(&mut stage, 6, 1);
    stage.apply();
    for (number, &window) in (1..=4).zip(&windows) {
        snapshot_of(&mut stage, client(number), window, PLACE);
        assert_eq!(bounds_passed(&mut stage), [], "its quarter, to the byte");
        assert_eq!(bytes_of(&stage, client(number)), 100);
        assert_eq!(stage.scene.client_snapshots().bytes, 100 * number);
        if number < 4 {
            snapshot_of(&mut stage, client(number), byte, PLACE);
            let passed = bounds_passed(&mut stage);
            assert_eq!(passed, [Bound::SnapshotBytesPerClient], "a byte past it");
        }
        assert_eq!(bytes_of(&stage, client(number)), 100, "nothing more held");
    }
    // A fifth client has its quarter whole, but the clients together have no more.
    snapshot_of(&mut stage, client(5), byte, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytes]);
    assert_eq!(stage.scene.client_snapshots().bytes, 400);
    assert_eq!(stage.scene.buffer_uses(BufferId(6)), 1, "its window's only");
    // Yuna's own take none of theirs, and no share bounds them but their whole.
    for &window in &windows[..4] {
        snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    }
    assert_eq!(bounds_passed(&mut stage), []);
    assert_eq!(bytes_of(&stage, Owner::Yuna), 400);
    snapshot_of(&mut stage, Owner::Yuna, byte, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytes]);
    assert_eq!(stage.scene.client_snapshots().bytes, 400);
}

#[test]
fn a_buffer_several_snapshots_reference_counts_its_bytes_once() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(400);
    let (window, _) = window_of(&mut stage, 1, 100);
    // A second surface of the window shows the same buffer.
    stage.surface(window, PLACE, 1, (4, 4));
    let first = snapshot_of(&mut stage, client(1), window, PLACE);
    let second = snapshot_of(&mut stage, client(1), window, PLACE);
    let other = snapshot_of(&mut stage, client(2), window, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
    let load = |snapshots| SnapshotLoad {
        snapshots,
        nodes: 3 * snapshots,
        bytes: 100,
    };
    assert_eq!(stage.scene.snapshots_of(client(1)), load(2));
    assert_eq!(stage.scene.snapshots_of(client(2)), load(1));
    assert_eq!(stage.scene.client_snapshots(), load(3));
    // Its bytes stay counted until the last that references it goes.
    stage.batch.destroy(first);
    stage.batch.destroy(other);
    stage.apply();
    assert_eq!(stage.scene.client_snapshots(), load(1));
    stage.batch.destroy(second);
    stage.apply();
    assert_eq!(stage.scene.client_snapshots(), SnapshotLoad::default());
    assert_eq!(stage.scene.snapshots_of(client(1)), SnapshotLoad::default());
}

#[test]
fn a_budget_lowered_ends_no_snapshot_and_takes_new_ones_only_once_under() {
    let mut stage = Stage::new();
    let (window, _) = window_of(&mut stage, 1, 100);
    let (small, _) = window_of(&mut stage, 2, 10);
    let snapshot = snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    assert_eq!(
        bounds_passed(&mut stage),
        [Bound::SnapshotBytes],
        "no budget before the core gives one"
    );
    stage.batch.destroy(snapshot);
    stage.scene.set_snapshot_budget(100);
    let snapshot = snapshot_of(&mut stage, Owner::Yuna, window, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
    // The last large output goes.
    stage.scene.set_snapshot_budget(50);
    assert_eq!(bytes_of(&stage, Owner::Yuna), 100);
    assert_eq!(stage.scene.node_state(snapshot), NodeState::Live);
    snapshot_of(&mut stage, Owner::Yuna, small, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytes]);
    stage.batch.destroy(snapshot);
    snapshot_of(&mut stage, Owner::Yuna, small, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
    assert_eq!(bytes_of(&stage, Owner::Yuna), 10);
}

#[test]
fn a_snapshot_that_references_no_buffer_needs_no_budget() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = stage.group(root, PLACE);
    stage.fill(window, PLACE);
    snapshot_of(&mut stage, client(1), window, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
}

#[test]
fn bytes_past_any_memory_are_refused_without_overflow() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let (huge, _) = window_of(&mut stage, 1, u64::MAX);
    let (byte, _) = window_of(&mut stage, 2, 1);
    snapshot_of(&mut stage, client(1), huge, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytesPerClient]);
    snapshot_of(&mut stage, Owner::Yuna, huge, PLACE);
    assert_eq!(bounds_passed(&mut stage), []);
    snapshot_of(&mut stage, Owner::Yuna, byte, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytes]);
    assert_eq!(bytes_of(&stage, Owner::Yuna), u64::MAX);
}

#[test]
fn a_buffer_of_no_bytes_is_refused() {
    let mut stage = Stage::new();
    let (_, surface) = window_of(&mut stage, 1, 1);
    stage.apply();
    let none = Some(buffer_of(2, 0));
    stage.batch.set_buffer(surface, none, 3, &[]);
    let refused = Refusal::InvalidValue {
        index: 0,
        node: surface,
    };
    assert_eq!(stage.try_apply(), Err(refused));
}

#[test]
fn a_snapshot_past_the_depth_bound_holds_nothing_and_one_moved_past_it_gives_up_what_it_held() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let (window, _) = window_of(&mut stage, 1, 64);
    let mut deepest = stage.root;
    for _ in 0..GROUP_DEPTH {
        deepest = stage.group(deepest, PLACE);
    }
    stage.apply();
    let past = stage.scene.new_node_id(client(1));
    let parent = Some(deepest);
    let batch = &mut stage.batch;
    batch.create_snapshot(past, parent, ZOrder::Top, window);
    assert_eq!(bounds_passed(&mut stage), [Bound::GroupDepth]);
    assert_eq!(stage.scene.client_snapshots(), SnapshotLoad::default());

    let moved = snapshot_of(&mut stage, client(1), window, PLACE);
    stage.apply();
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 2);
    stage.batch.move_node(moved, parent, ZOrder::Top);
    assert_eq!(bounds_passed(&mut stage), [Bound::GroupDepth]);
    assert_eq!(stage.scene.client_snapshots(), SnapshotLoad::default());
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1);
}

#[test]
fn a_snapshot_whose_id_is_past_the_node_bound_is_accepted_and_holds_nothing() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let (window, _) = window_of(&mut stage, 1, 64);
    let ids: Vec<NodeId> = (0..=NODES_PER_CLIENT)
        .map(|_| stage.scene.new_node_id(client(7)))
        .collect();
    let past = ids[NODES_PER_CLIENT];
    let root = Some(stage.root);
    let batch = &mut stage.batch;
    batch.create_snapshot(past, root, ZOrder::Top, window);
    // A snapshot of an id past a bound freezes nothing either.
    batch.create_snapshot(ids[0], root, ZOrder::Top, past);
    stage.apply();
    assert_eq!(stage.scene.node_state(past), NodeState::Inert);
    let nothing = SnapshotLoad {
        snapshots: 1,
        ..SnapshotLoad::default()
    };
    assert_eq!(stage.scene.client_snapshots(), nothing);
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1);
}

#[test]
fn a_snapshot_or_a_preview_of_what_is_not_a_created_group_is_refused_whole() {
    let mut stage = Stage::new();
    let (window, surface) = window_of(&mut stage, 1, 64);
    let handed = stage.id();
    let gone = stage.group(window, PLACE);
    let preview = stage.id();
    let root = Some(stage.root);
    let batch = &mut stage.batch;
    batch.create_preview(preview, root, ZOrder::Top, window);
    stage.apply();
    stage.batch.destroy(gone);
    stage.apply();
    let not_a_group = |node, named| Refusal::NotAGroup {
        index: 1,
        node,
        named,
    };
    for preview_too in [false, true] {
        let node = stage.id();
        let cases = [
            (surface, not_a_group(node, surface)),
            (preview, not_a_group(node, preview)),
            (
                handed,
                Refusal::NotCreated {
                    index: 1,
                    node: handed,
                },
            ),
            (
                gone,
                Refusal::UnknownNode {
                    index: 1,
                    node: gone,
                },
            ),
        ];
        for (named, refused) in cases {
            stage.batch.set_opacity(window, 0.5);
            if preview_too {
                let batch = &mut stage.batch;
                batch.create_preview(node, root, ZOrder::Top, named);
            } else {
                let batch = &mut stage.batch;
                batch.create_snapshot(node, root, ZOrder::Top, named);
            }
            assert_eq!(stage.try_apply(), Err(refused));
            assert_eq!(stage.scene.node_state(node), NodeState::Handed);
        }
    }
}

#[test]
fn what_draws_nothing_of_its_own_is_refused_on_a_snapshot_and_a_preview() {
    let mut stage = Stage::new();
    let (window, _) = window_of(&mut stage, 1, 64);
    stage.scene.set_snapshot_budget(u64::MAX);
    let snapshot = snapshot_of(&mut stage, client(1), window, PLACE);
    let preview = stage.id();
    let root = Some(stage.root);
    let batch = &mut stage.batch;
    batch.create_preview(preview, root, ZOrder::Top, window);
    stage.apply();
    let child = stage.id();
    for node in [snapshot, preview] {
        let wrong = Err(Refusal::WrongKind { index: 0, node });
        stage.batch.set_corner_radius(node, 1.0);
        assert_eq!(stage.try_apply(), wrong);
        stage.batch.set_opaque_region(node, &[]);
        assert_eq!(stage.try_apply(), wrong);
        stage.batch.set_snaps_corner(node, true);
        assert_eq!(stage.try_apply(), wrong);
        stage.batch.set_buffer(node, None, 1, &[]);
        assert_eq!(stage.try_apply(), wrong);
        stage.batch.create_fill(child, Some(node), ZOrder::Top);
        let under = Refusal::NotAGroup {
            index: 0,
            node: child,
            named: node,
        };
        assert_eq!(stage.try_apply(), Err(under));
    }
}

// ----- The releases -----

/// A stage whose budget no test reaches, with a window of one surface showing buffer 1, and a
/// snapshot of it.
fn frozen_window() -> (Stage, NodeId, NodeId, NodeId) {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let (window, surface) = window_of(&mut stage, 1, 64);
    let snapshot = snapshot_of(&mut stage, client(1), window, PLACE);
    stage.apply();
    (stage, window, surface, snapshot)
}

#[test]
fn a_window_destroyed_leaves_its_buffer_to_its_snapshot_until_that_goes() {
    let (mut stage, window, surface, snapshot) = frozen_window();
    let view = stage.view(20, 20, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.destroy(window);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1);
    let list = latch(&mut stage.scene, view, 2);
    let drawn = entries_through(&list, snapshot);
    assert_eq!(drawn.len(), 1, "it still draws the window");
    assert_eq!(drawn[0].node, surface, "in its surface's name");
    // Its texture is the one the window's content is in; one behind is uploaded whole.
    assert_eq!(list.upload(&drawn[0], 1), Upload::Nothing);
    assert_eq!(list.upload(&drawn[0], 0), Upload::Whole);
    give_back(&mut stage.scene, list);
    stage.batch.destroy(snapshot);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
    let list = latch(&mut stage.scene, view, 3);
    assert_eq!(list.entries().len(), 0);
    assert_eq!(damage_rects(&list), [pixels(0, 0, 4, 4)]);
}

#[test]
fn a_window_frozen_and_destroyed_in_one_batch_is_kept() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let (window, _) = window_of(&mut stage, 1, 64);
    stage.apply();
    let snapshot = snapshot_of(&mut stage, client(1), window, PLACE);
    stage.batch.destroy(window);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    // And a snapshot made and destroyed in one batch holds nothing after it.
    let again = stage.scene.new_node_id(client(1));
    let root = Some(stage.root);
    let (window, _) = window_of(&mut stage, 2, 64);
    let batch = &mut stage.batch;
    batch.create_snapshot(again, root, ZOrder::Top, window);
    batch.destroy(window);
    batch.destroy(again);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(2)]);
    assert_eq!(stage.scene.client_snapshots().snapshots, 1);
    stage.batch.destroy(snapshot);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
}

#[test]
fn a_snapshot_destroyed_with_a_list_out_releases_its_buffer_when_the_list_returns() {
    let (mut stage, window, _, snapshot) = frozen_window();
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(
        stage.scene.buffer_uses(BufferId(1)),
        4,
        "the window's, the snapshot's, and an entry for each in the list"
    );
    stage.batch.destroy(window);
    stage.batch.destroy(snapshot);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    assert_eq!(give_back(&mut stage.scene, list), [BufferId(1)]);
}

#[test]
fn a_buffer_replaced_after_it_was_frozen_is_released_with_the_snapshot() {
    let (mut stage, _, surface, snapshot) = frozen_window();
    stage
        .batch
        .set_buffer(surface, Some(buffer_of(2, 64)), 2, &[]);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    // A new buffer replaced in its turn, which nothing froze, goes at once.
    stage
        .batch
        .set_buffer(surface, Some(buffer_of(3, 64)), 3, &[]);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(2)]);
    stage.batch.destroy(snapshot);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
}

#[test]
fn a_buffer_two_snapshots_hold_is_released_once_with_the_last() {
    let (mut stage, window, _, first) = frozen_window();
    // A second surface shows the same buffer: the second snapshot holds two uses of it.
    stage.surface(window, PLACE, 1, (4, 4));
    let second = snapshot_of(&mut stage, client(2), window, PLACE);
    stage.apply();
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 5);
    stage.batch.destroy(window);
    stage.batch.destroy(second);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    stage.batch.destroy(first);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
}

#[test]
fn a_snapshot_goes_with_the_group_that_holds_it() {
    let (mut stage, window, _, snapshot) = frozen_window();
    let root = stage.root;
    let workspace = stage.group(root, PLACE);
    let batch = &mut stage.batch;
    batch.move_node(snapshot, Some(workspace), ZOrder::Top);
    batch.destroy(window);
    stage.apply();
    stage.batch.destroy(workspace);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
    assert_eq!(stage.scene.client_snapshots(), SnapshotLoad::default());
}

#[test]
fn a_snapshot_past_a_bound_leaves_its_window_s_buffer_to_be_released_with_it() {
    let mut stage = Stage::new();
    let (window, _) = window_of(&mut stage, 1, 64);
    // No budget was given: it is inert.
    snapshot_of(&mut stage, client(1), window, PLACE);
    assert_eq!(bounds_passed(&mut stage), [Bound::SnapshotBytes]);
    stage.batch.destroy(window);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
}

#[test]
fn a_gpu_reset_and_a_view_removed_end_the_lists_uses_and_none_of_a_snapshots() {
    let (mut stage, window, _, snapshot) = frozen_window();
    let view = stage.view(20, 20, 120);
    let other = stage.view(20, 20, 150);
    let lists = [
        latch(&mut stage.scene, view, 1),
        latch(&mut stage.scene, other, 1),
    ];
    stage.scene.remove_view(other).expect("the view");
    stage.batch.destroy(window);
    stage.apply();
    for list in lists {
        assert_eq!(give_back(&mut stage.scene, list), []);
    }
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1, "the snapshot's");
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(entries_through(&list, snapshot).len(), 1);
    give_back(&mut stage.scene, list);
    stage.batch.destroy(snapshot);
    stage.apply();
    assert_eq!(stage.effects.released(), [BufferId(1)]);
}

#[test]
fn a_snapshot_keeps_its_windows_colour_descriptions() {
    let (mut stage, window, surface, _) = frozen_window();
    let own = description(7);
    stage.batch.set_description(surface, Some(&own));
    let snapshot = snapshot_of(&mut stage, client(1), window, PLACE);
    stage.batch.destroy(window);
    // Another description would take its place in the table, were it freed.
    let root = stage.root;
    let fill = stage.fill(root, PLACE);
    stage.batch.set_description(fill, Some(&description(8)));
    stage.apply();
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    let index = entries_through(&list, snapshot)[0].description;
    let index = index.expect("the surface had one");
    assert_eq!(list.description(index), Some(&own));
}

// ----- What it draws -----

#[test]
fn a_snapshot_at_its_windows_place_draws_it_exactly_at_1_1_25_and_1_5() {
    for count in [120, 150, 180] {
        for x11 in [false, true] {
            for transform in [Transform::Normal, Transform::Rotate90] {
                let mut stage = Stage::new();
                stage.scene.set_snapshot_budget(u64::MAX);
                let Window { group, place, .. } = stage.window(x11);
                let snapshot = snapshot_of(&mut stage, client(1), group, place);
                stage.apply();
                let mut config = common::config(stage.root, 400, 400, count);
                config.transform = transform;
                let view = stage.scene.add_view(config).expect("a view");
                let list = latch(&mut stage.scene, view, 1);
                let window: Vec<_> = entries_direct(&list).into_iter().map(look).collect();
                let frozen: Vec<_> = entries_through(&list, snapshot).iter().map(look).collect();
                assert_eq!(window.len(), 4, "everything the window holds is drawn");
                assert_eq!(frozen, window, "at {count} 120ths, X11: {x11}");
                give_back(&mut stage.scene, list);

                // The window closes under it: what is left is the same still.
                stage.batch.destroy(group);
                stage.apply();
                let list = latch(&mut stage.scene, view, 2);
                assert_eq!(entries_direct(&list).len(), 0);
                let alone: Vec<_> = entries_through(&list, snapshot).iter().map(look).collect();
                assert_eq!(alone, window);
            }
        }
    }
}

#[test]
fn a_snapshot_moved_by_whole_pixels_keeps_every_size_and_offset() {
    // A window that slides while it closes: at a fractional scale, each step places its corner
    // once, and what it holds from it.
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let Window { group, place, .. } = stage.window(false);
    let snapshot = snapshot_of(&mut stage, client(1), group, place);
    stage.batch.destroy(group);
    stage.apply();
    let view = stage.view(400, 400, 150);
    let list = latch(&mut stage.scene, view, 1);
    let before: Vec<_> = (entries_through(&list, snapshot).iter())
        .map(|entry| entry.destination)
        .collect();
    give_back(&mut stage.scene, list);
    stage.batch.set_position(
        snapshot,
        Point {
            x: place.x + 8.0,
            y: place.y + 4.0,
        },
    );
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let after = entries_through(&list, snapshot).iter();
    for (old, new) in before.iter().zip(after.map(|entry| entry.destination)) {
        assert_eq!((new.x, new.y), (old.x + 10, old.y + 5));
        assert_eq!((new.width, new.height), (old.width, old.height));
    }
}

#[test]
fn nothing_that_becomes_of_its_window_changes_a_snapshot() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let Window {
        group,
        place,
        surface,
        fill,
        ..
    } = stage.window(false);
    let snapshot = snapshot_of(&mut stage, client(1), group, place);
    stage.apply();
    // A view of the snapshot alone.
    let config = common::config(snapshot, 200, 200, 150);
    let view = stage.scene.add_view(config).expect("a view");
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(entries_through(&list, snapshot).len(), 4);
    give_back(&mut stage.scene, list);

    let whole = BufferRect {
        x: 0,
        y: 0,
        width: 90,
        height: 60,
    };
    stage.batch.damage_surface(surface, 2, &[whole]);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    stage.batch.set_position(surface, Point { x: 1.0, y: 1.0 });
    stage.batch.set_colour(fill, common::colour(5));
    stage.batch.set_size(group, Size { w: 10.0, h: 10.0 });
    stage.batch.set_opacity(group, 0.5);
    stage.batch.set_never_captured(group, true);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    stage.batch.set_buffer(surface, None, 3, &[]);
    stage.batch.destroy(fill);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    stage.batch.destroy(group);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_snapshot_is_stretched_to_its_size_and_fades() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let group = stage.group(root, Rect::new(10.0, 10.0, 100.0, 50.0));
    stage.batch.set_snaps_corner(group, true);
    stage.batch.set_opacity(group, 0.5);
    let left = stage.fill(group, Rect::new(0.0, 0.0, 33.0, 50.0));
    let right = stage.fill(group, Rect::new(33.0, 0.0, 67.0, 50.0));
    stage.batch.set_corner_radius(right, 4.0);
    // A crossfade's: to a window twice as wide and half as tall.
    let place = Rect::new(20.0, 30.0, 201.0, 25.0);
    let snapshot = snapshot_of(&mut stage, client(1), group, place);
    stage.batch.set_opacity(snapshot, 0.5);
    stage.batch.destroy(group);
    stage.apply();
    let view = stage.view(400, 200, 120);
    let list = latch(&mut stage.scene, view, 1);
    let left = entry_of(&list, left).expect("drawn");
    let right = entry_of(&list, right).expect("drawn");
    // 33 × 2.01 = 66.33: one edge, shared.
    let place = |entry: &yuna_scene::Entry| {
        let at = entry.destination;
        (at.x, at.y, at.width, at.height)
    };
    assert_eq!(place(left), (20, 30, 66, 25));
    assert_eq!(place(right), (86, 30, 135, 25));
    assert_eq!(right.corner_radius, 2.0, "by the lesser stretch");
    assert_eq!((left.opacity, right.opacity), (1.0, 1.0));
    assert!(!left.opaque);
    // The snapshot's opacity, times the one its window was frozen at.
    let [group] = list.groups() else {
        panic!("one group, got {:?}", list.groups());
    };
    assert_eq!((group.node, group.opacity), (snapshot, 0.25));
    assert_eq!((list.opacity_over_all(0), group.apart), (0.25, false));
}

#[test]
fn a_window_of_no_size_and_a_window_under_an_inert_group_freeze_as_nothing_drawn() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let flat = stage.group(root, Rect::new(0.0, 0.0, 0.0, 10.0));
    stage.fill(flat, PLACE);
    let first = snapshot_of(&mut stage, client(1), flat, PLACE);
    let mut deepest = root;
    for _ in 0..=GROUP_DEPTH {
        deepest = stage.group(deepest, PLACE);
    }
    let second = snapshot_of(&mut stage, client(1), deepest, PLACE);
    stage.apply();
    assert_eq!(stage.scene.node_state(deepest), NodeState::Inert);
    let load = SnapshotLoad {
        snapshots: 2,
        nodes: 2,
        bytes: 0,
    };
    assert_eq!(
        stage.scene.client_snapshots(),
        load,
        "the first's group and fill"
    );
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(entries_through(&list, first).len(), 0);
    assert_eq!(entries_through(&list, second).len(), 0);
    assert!(list.throughs().is_empty(), "a run holds an entry at least");
}

#[test]
fn a_snapshots_entries_lie_together_in_its_place_among_its_siblings() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let Window { group, place, .. } = stage.window(false);
    let snapshot = snapshot_of(&mut stage, client(1), group, place);
    let front = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(400, 400, 120);
    let list = latch(&mut stage.scene, view, 1);
    let [run] = list.throughs() else {
        panic!("one run, got {:?}", list.throughs());
    };
    assert_eq!(run.through, Through::Snapshot(snapshot));
    assert_eq!(run.entries, 4..8, "in front of its window's four entries");
    assert_eq!(list.entries()[8].node, front);
}

// ----- Its marks and the lock -----

#[test]
fn a_never_captured_windows_snapshot_is_blank_in_a_capture_after_the_window_is_gone() {
    // The mark on the window, or on a group that holds it.
    for above in [false, true] {
        let mut stage = Stage::new();
        stage.scene.set_snapshot_budget(u64::MAX);
        let root = stage.root;
        let workspace = stage.group(root, Rect::new(0.0, 0.0, 400.0, 400.0));
        let Window { group, place, .. } = stage.window(false);
        let batch = &mut stage.batch;
        batch.move_node(group, Some(workspace), ZOrder::Top);
        batch.set_never_captured(if above { workspace } else { group }, true);
        let snapshot = snapshot_of(&mut stage, client(1), group, place);
        stage.batch.destroy(workspace);
        stage.apply();
        let output = stage.view(400, 400, 120);
        let list = latch(&mut stage.scene, output, 1);
        assert_eq!(entries_through(&list, snapshot).len(), 4);
        give_back(&mut stage.scene, list);

        let capture = view_with(&mut stage, capture_filter(false), None);
        // Nothing done to the snapshot's own mark clears it.
        stage.batch.set_never_captured(snapshot, false);
        stage.apply();
        let list = latch(&mut stage.scene, capture, 1);
        let [blank] = list.entries() else {
            panic!("one blank, got {:?}", list.entries());
        };
        assert_eq!(blank.node, snapshot, "in its own name");
        assert!(matches!(blank.content, Content::Fill(fill) if fill == common::BLACK));
        assert!(blank.opaque && blank.opacity == 1.0);
        assert!(list.throughs().is_empty());
        assert!(list.copy_of().is_none());
    }
}

#[test]
fn a_snapshots_and_a_previews_blank_show_where_their_windows_own_does() {
    // Cut by the window's clip, and none where the window shows nothing.
    for (clip, opacity) in [(true, 1.0), (true, 0.5), (false, 0.0)] {
        let mut stage = Stage::new();
        stage.scene.set_snapshot_budget(u64::MAX);
        let root = stage.root;
        let Window { group, place, .. } = stage.window(false);
        let part = clip.then_some(Rect::new(10.2, 5.4, 30.3, 20.1));
        stage.batch.set_clip(group, part);
        stage.batch.set_opacity(group, opacity);
        stage.batch.set_never_captured(group, true);
        let snapshot = snapshot_of(&mut stage, client(1), group, place);
        let preview = stage.id();
        let batch = &mut stage.batch;
        batch.create_preview(preview, Some(root), ZOrder::Top, group);
        stage.place(preview, place);
        stage.apply();
        let mut config = common::config(root, 400, 400, 150);
        config.filter = Filter {
            blank_never_captured: true,
            cursors: true,
        };
        let capture = stage.scene.add_view(config).expect("a view");
        let list = latch(&mut stage.scene, capture, 1);
        let shown = |node| entry_of(&list, node).map(|entry| (entry.visible, entry.opacity));
        assert_eq!(shown(group).is_some(), opacity > 0.0);
        assert_eq!(shown(snapshot), shown(group));
        assert_eq!(shown(preview), shown(group));
    }
}

#[test]
fn a_mark_inside_a_window_acts_inside_its_snapshot() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let Window {
        group,
        place,
        fill,
        subsurface,
        ..
    } = stage.window(false);
    stage.batch.set_never_captured(subsurface, true);
    stage.batch.set_cursor(fill, true);
    let snapshot = snapshot_of(&mut stage, client(1), group, place);
    stage.batch.destroy(group);
    stage.apply();
    let output = stage.view(400, 400, 120);
    let list = latch(&mut stage.scene, output, 1);
    let shown = *entry_of(&list, subsurface)
        .map(|entry| &entry.visible)
        .expect("shown");
    give_back(&mut stage.scene, list);
    let capture = view_with(&mut stage, capture_filter(false), None);
    let list = latch(&mut stage.scene, capture, 1);
    let drawn = entries_through(&list, snapshot);
    assert_eq!(drawn.len(), 3, "the cursor is left out");
    let blank = drawn.iter().find(|entry| entry.node == subsurface);
    let blank = blank.expect("the subsurface's blank");
    assert_eq!(blank.content, Content::Fill(common::BLACK));
    assert_eq!(blank.visible, shown);
}

#[test]
fn no_snapshot_and_no_preview_shows_while_the_scene_is_locked() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let Window { group, place, .. } = stage.window(false);
    let snapshot = snapshot_of(&mut stage, Owner::Yuna, group, place);
    let preview = stage.scene.new_node_id(Owner::Yuna);
    let batch = &mut stage.batch;
    batch.create_preview(preview, Some(root), ZOrder::Top, group);
    stage.place(preview, place);
    // Even marked shown while locked, in the lock's own group.
    let lock = stage.scene.new_node_id(Owner::Yuna);
    let batch = &mut stage.batch;
    batch.create_group(lock, Some(root), ZOrder::Top);
    batch.set_shown_locked(lock, true);
    stage.place(lock, Rect::new(0.0, 0.0, 400.0, 400.0));
    let ground = stage.fill(lock, Rect::new(0.0, 0.0, 5.0, 5.0));
    let batch = &mut stage.batch;
    batch.move_node(snapshot, Some(lock), ZOrder::Top);
    batch.move_node(preview, Some(lock), ZOrder::Top);
    stage.apply();
    let view = stage.view(400, 400, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(list.throughs().len(), 2);
    give_back(&mut stage.scene, list);
    stage.batch.set_locked(true);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [ground]);
    // A view of the snapshot alone shows nothing either.
    let config = common::config(snapshot, 100, 100, 120);
    let alone = stage.scene.add_view(config).expect("a view");
    let list = latch(&mut stage.scene, alone, 1);
    assert!(list.entries().is_empty());
}
