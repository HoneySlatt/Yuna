//! Each bound of ADR-0188 reached: the one node over it inert and undrawn while the rest of its
//! batch applies; the reserved nodes of Yuna's that no client takes; 16 views; a view's lists out,
//! no more than its frames in flight; 16 buffer ages; 32 rectangles of damage merged by least added area; 8 opaque rectangles
//! and 64 hidden ones; 8 generations of upload history; 16,384 entries. (The 256 descriptions are
//! in `interning`.)

use yuna_scene::{
    BUFFER_AGES, Bound, BufferSize, CLIENT_NODES, DAMAGE_RECTS, Damage, ENTRIES_PER_LIST, Effects,
    GROUP_DEPTH, HIDDEN_RECTS, Inert, LISTS_PER_VIEW, Latch, NODES_PER_CLIENT, NewBuffer, NodeId,
    NodeState, OPAQUE_RECTS, Owner, UPLOAD_HISTORY, Upload, VIEWS, ViewRefusal, YUNA_NODES, ZOrder,
};
use yuna_types::{BufferId, BufferRect, ClientId, FrameId, Point, Rect, Size};

use crate::common::{
    self, Stage, colour, covered, damage_rects, entry_of, give_back, latch, latch_and_return,
    pixels,
};

#[test]
fn a_clients_node_past_its_bound_is_inert_undrawn_and_the_rest_applies() {
    let mut stage = Stage::new();
    let full = Owner::Client(ClientId(99));
    for _ in 0..NODES_PER_CLIENT {
        stage.scene.new_node_id(full);
    }
    let over = stage.scene.new_node_id(full);
    let over_surface = stage.scene.new_node_id(full);
    assert_eq!(stage.scene.node_state(over), NodeState::Inert);
    let root = stage.root;
    stage.batch.create_fill(over, Some(root), ZOrder::Top);
    stage.batch.set_size(over, Size { w: 50.0, h: 50.0 });
    stage.batch.set_colour(over, common::WHITE);
    stage
        .batch
        .create_surface(over_surface, Some(root), ZOrder::Top);
    let other = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    assert_eq!(
        stage.effects.inert(),
        &[
            Inert {
                node: over,
                bound: Bound::NodesPerClient
            },
            Inert {
                node: over_surface,
                bound: Bound::NodesPerClient
            }
        ]
    );
    assert_eq!(stage.scene.node_state(other), NodeState::Live);
    // Later operations on it are accepted and ignored; a buffer given to it is released at once.
    stage.batch.set_position(over, Point { x: 1.0, y: 1.0 });
    stage.batch.set_buffer(
        over_surface,
        Some(NewBuffer {
            id: BufferId(5),
            size: BufferSize {
                width: 4,
                height: 4,
            },
            bytes: 64,
        }),
        1,
        &[],
    );
    stage.apply();
    assert_eq!(stage.effects.released(), &[BufferId(5)]);
    let view = stage.view(100, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [other], "the inert nodes are never drawn");
    give_back(&mut stage.scene, list);
    stage.batch.destroy(over);
    stage.apply();
}

#[test]
fn the_scenes_clients_fill_it_and_yunas_reserved_nodes_stay_free() {
    let mut stage = Stage::new();
    let clients = CLIENT_NODES / NODES_PER_CLIENT;
    for client in 0..clients {
        for _ in 0..NODES_PER_CLIENT {
            let id = stage
                .scene
                .new_node_id(Owner::Client(ClientId(100 + client as u64)));
            assert_eq!(stage.scene.node_state(id), NodeState::Handed);
        }
    }
    // Stage's own fills were none: the clients hold exactly the bound.
    assert_eq!(stage.scene.client_nodes(), CLIENT_NODES);
    let late = stage.scene.new_node_id(Owner::Client(ClientId(1)));
    assert_eq!(stage.scene.node_state(late), NodeState::Inert);
    let root = stage.root;
    stage.batch.create_fill(late, Some(root), ZOrder::Top);
    stage.apply();
    assert_eq!(
        stage.effects.inert(),
        &[Inert {
            node: late,
            bound: Bound::ClientNodes
        }]
    );
    // Yuna's nodes are never taken by clients: the root holds one, the rest are there.
    for _ in 1..YUNA_NODES {
        let id = stage.scene.new_node_id(Owner::Yuna);
        assert_eq!(stage.scene.node_state(id), NodeState::Handed);
    }
    assert_eq!(stage.scene.nodes_of(Owner::Yuna), YUNA_NODES);
    let past = stage.scene.new_node_id(Owner::Yuna);
    assert_eq!(stage.scene.node_state(past), NodeState::Inert);
    stage.batch.create_group(past, None, ZOrder::Top);
    stage.apply();
    assert_eq!(
        stage.effects.inert(),
        &[Inert {
            node: past,
            bound: Bound::YunaNodes
        }]
    );
}

#[test]
fn a_node_deeper_than_the_bound_is_inert() {
    let mut stage = Stage::new();
    let mut parent = stage.root;
    let mut chain = Vec::new();
    for _ in 0..=GROUP_DEPTH {
        parent = stage.group(parent, Rect::new(0.0, 0.0, 100.0, 100.0));
        chain.push(parent);
    }
    let deepest = *chain.last().expect("a chain");
    let fill = stage.fill(chain[GROUP_DEPTH - 2], Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    // The root is at depth 0: the chain's last is GROUP_DEPTH + 1 deep.
    assert_eq!(
        stage.effects.inert(),
        &[Inert {
            node: deepest,
            bound: Bound::GroupDepth
        }]
    );
    assert_eq!(
        stage.scene.node_state(chain[GROUP_DEPTH - 1]),
        NodeState::Live
    );
    let view = stage.view(50, 50, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert!(
        entry_of(&list, fill).is_some(),
        "a node at the bound is drawn"
    );
    give_back(&mut stage.scene, list);
    // A subtree moved where its bottom would pass the bound: the node moved is made inert.
    let root = stage.root;
    let holder = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let inside = stage.fill(holder, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    stage
        .batch
        .move_node(holder, Some(chain[GROUP_DEPTH - 2]), ZOrder::Top);
    stage.apply();
    assert_eq!(
        stage.effects.inert(),
        &[Inert {
            node: holder,
            bound: Bound::GroupDepth
        }]
    );
    assert_eq!(stage.scene.node_state(inside), NodeState::Live);
}

#[test]
fn a_scene_holds_sixteen_views_and_refuses_the_next() {
    let mut stage = Stage::new();
    let views: Vec<_> = (0..VIEWS).map(|_| stage.view(10, 10, 120)).collect();
    let root = stage.root;
    assert_eq!(
        stage.scene.add_view(common::config(root, 10, 10, 120)),
        Err(ViewRefusal::TooManyViews)
    );
    stage.scene.remove_view(views[3]).expect("a view");
    assert!(
        stage
            .scene
            .add_view(common::config(root, 10, 10, 120))
            .is_ok()
    );
    let mut bad = common::config(root, 10, 10, 120);
    bad.frames_in_flight = 3;
    stage.scene.remove_view(views[4]).expect("a view");
    assert_eq!(
        stage.scene.add_view(bad),
        Err(ViewRefusal::InvalidFramesInFlight)
    );
}

#[test]
fn a_view_latches_no_more_lists_than_its_frames_in_flight() {
    for frames_in_flight in [1, 2] {
        let mut stage = Stage::new();
        let root = stage.root;
        let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
        stage.apply();
        let mut config = common::config(root, 20, 20, 120);
        config.frames_in_flight = frames_in_flight;
        let view = stage.scene.add_view(config).expect("a view");
        let in_flight = usize::from(frames_in_flight);
        // The pool holds one list more than may be out.
        assert!(in_flight < LISTS_PER_VIEW);
        let mut out = Vec::new();
        let mut effects = Effects::new();
        for frame in 0..=in_flight {
            stage.batch.set_colour(fill, colour(frame as u32));
            stage.apply();
            match stage.scene.latch(view, FrameId(frame as u64), &mut effects) {
                Ok(Latch::List(list)) => out.push(list),
                Ok(Latch::Busy) => assert_eq!(
                    frame, in_flight,
                    "busy once as many lists as its frames in flight are out"
                ),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(out.len(), in_flight);
        assert_eq!(stage.scene.lists_out(view), Some(in_flight));
        give_back(&mut stage.scene, out.remove(0));
        assert!(matches!(
            stage.scene.latch(view, FrameId(9), &mut effects),
            Ok(Latch::List(_))
        ));
    }
}

#[test]
fn sixteen_ages_are_kept_and_an_older_buffer_is_drawn_whole() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(20, 20, 120);
    for frame in 1..=20u32 {
        stage.batch.set_colour(fill, colour(frame));
        stage.apply();
        let list = latch(&mut stage.scene, view, u64::from(frame));
        // The list of frame n knows the ages its view drew before it, at most 16.
        let known = ((frame - 1) as usize).min(BUFFER_AGES);
        for age in 0..=BUFFER_AGES + 1 {
            let whole = matches!(list.damage(age), Damage::Whole);
            assert_eq!(whole, age == 0 || age > known, "frame {frame}, age {age}");
        }
        give_back(&mut stage.scene, list);
    }
}

#[test]
fn past_32_rectangles_the_pair_adding_least_area_merges() {
    let mut stage = Stage::new();
    let root = stage.root;
    let mut fills: Vec<NodeId> = (0..DAMAGE_RECTS as u32 + 1)
        .map(|index| stage.fill(root, Rect::new(f64::from(index) * 10.0, 0.0, 1.0, 1.0)))
        .collect();
    // Two more side by side: merging them adds nothing.
    fills.push(stage.fill(root, Rect::new(500.0, 5.0, 1.0, 1.0)));
    fills.push(stage.fill(root, Rect::new(501.0, 5.0, 1.0, 1.0)));
    stage.apply();
    let view = stage.view(600, 10, 120);
    latch_and_return(&mut stage.scene, view, 1);
    for fill in &fills {
        stage.batch.set_colour(*fill, colour(3));
    }
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let rects = damage_rects(&list);
    assert_eq!(rects.len(), DAMAGE_RECTS);
    assert!(rects.contains(&pixels(500, 5, 2, 1)), "{rects:?}");
    // Every changed pixel is drawn again, and the merges cost few others.
    let damaged = covered(&rects, 600, 10);
    for index in 0..=DAMAGE_RECTS as u32 {
        assert!(damaged[(index * 10) as usize]);
    }
    let area: u32 = rects.iter().map(|rect| rect.width * rect.height).sum();
    assert!(area <= 35 + 2 * 9, "{area} pixels drawn again");
    give_back(&mut stage.scene, list);
}

/// Changes the colour of every fill of `behind`, latches, and gives the pixels of the view drawn
/// again.
fn damaged_behind(
    stage: &mut Stage,
    view: yuna_scene::ViewId,
    behind: &[NodeId],
    width: u32,
) -> Vec<bool> {
    latch_and_return(&mut stage.scene, view, 1);
    for fill in behind {
        stage.batch.set_colour(*fill, colour(5));
    }
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let damaged = covered(&damage_rects(&list), width, 10);
    give_back(&mut stage.scene, list);
    damaged
}

#[test]
fn past_8_opaque_rectangles_the_smallest_are_dropped() {
    let mut stage = Stage::new();
    let root = stage.root;
    // Behind, a fill under each opaque rectangle of the fill in front.
    let mut rects: Vec<Rect> = (0..OPAQUE_RECTS)
        .map(|index| Rect::new(index as f64 * 10.0, 0.0, 10.0, 10.0))
        .collect();
    rects.push(Rect::new(85.0, 5.0, 1.0, 1.0));
    rects.push(Rect::new(95.0, 5.0, 1.0, 1.0));
    let behind: Vec<NodeId> = rects.iter().map(|rect| stage.fill(root, *rect)).collect();
    let front = stage.fill(root, Rect::new(0.0, 0.0, 100.0, 10.0));
    stage.batch.set_opaque_region(front, &rects);
    stage.apply();
    let view = stage.view(100, 10, 120);
    let damaged = damaged_behind(&mut stage, view, &behind, 100);
    let at = |x: usize, y: usize| damaged[y * 100 + x];
    assert!(
        at(85, 5) && at(95, 5),
        "the two smallest were dropped: they hide nothing"
    );
    assert!(
        (0..80).all(|x| !at(x, 5)),
        "the eight largest hide what is behind them"
    );
}

#[test]
fn past_64_hidden_rectangles_the_largest_are_kept() {
    let mut stage = Stage::new();
    let root = stage.root;
    let large: Vec<Rect> = (0..HIDDEN_RECTS)
        .map(|index| Rect::new(index as f64 * 5.0, 0.0, 3.0, 3.0))
        .collect();
    let small: Vec<Rect> = (0..6)
        .map(|index| Rect::new(index as f64 * 5.0, 6.0, 1.0, 1.0))
        .collect();
    let all: Vec<Rect> = large.iter().chain(&small).copied().collect();
    let behind: Vec<NodeId> = all.iter().map(|rect| stage.fill(root, *rect)).collect();
    // In front, an opaque fill over each; the small ones frontmost, so seen first.
    for rect in large.iter().chain(&small) {
        stage.fill(root, *rect);
    }
    stage.apply();
    let width = 5 * HIDDEN_RECTS as u32;
    let view = stage.view(width, 10, 120);
    let damaged = damaged_behind(&mut stage, view, &behind, width);
    let at = |x: f64, y: f64| damaged[y as usize * width as usize + x as usize];
    assert!(
        small.iter().all(|rect| at(rect.x, rect.y)),
        "the smallest hide nothing"
    );
    assert!(
        large.iter().all(|rect| !at(rect.x + 1.0, rect.y + 1.0)),
        "the largest kept hide"
    );
}

#[test]
fn eight_generations_of_upload_history_and_older_is_whole() {
    let mut stage = Stage::new();
    let root = stage.root;
    let surface = stage.surface(root, Rect::new(0.0, 0.0, 20.0, 20.0), 1, (20, 20));
    stage.apply();
    let view = stage.view(20, 20, 120);
    latch_and_return(&mut stage.scene, view, 1);
    // Nine commits, generations 2 to 10, each one pixel at x = generation.
    for generation in 2..=10u32 {
        let damage = [BufferRect {
            x: generation,
            y: 0,
            width: 1,
            height: 1,
        }];
        stage
            .batch
            .damage_surface(surface, u64::from(generation), &damage);
        stage.apply();
    }
    let list = latch(&mut stage.scene, view, 2);
    let entry = entry_of(&list, surface).expect("drawn");
    assert_eq!(list.upload(entry, 10), Upload::Nothing);
    assert_eq!(
        list.upload(entry, 5),
        Upload::Rect(BufferRect {
            x: 6,
            y: 0,
            width: 5,
            height: 1
        })
    );
    // UPLOAD_HISTORY steps reach back from 10 to 10 − 8 = 2; generation 1 is older.
    assert_eq!(UPLOAD_HISTORY, 8);
    assert!(matches!(list.upload(entry, 2), Upload::Rect(_)));
    assert_eq!(list.upload(entry, 1), Upload::Whole);
    assert_eq!(
        list.upload(entry, 7_000),
        Upload::Whole,
        "a generation never held"
    );
    give_back(&mut stage.scene, list);
}

#[test]
fn past_16384_entries_the_bottom_ones_are_left_out() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fills: Vec<NodeId> = (0..ENTRIES_PER_LIST + 16)
        .map(|_| {
            let node = stage.id();
            stage.batch.create_fill(node, Some(root), ZOrder::Top);
            stage.batch.set_size(node, Size { w: 1.0, h: 1.0 });
            stage.batch.set_colour(node, common::WHITE);
            node
        })
        .collect();
    stage.apply();
    let view = stage.view(4, 4, 120);
    let mut effects = Effects::new();
    let Ok(Latch::List(list)) = stage.scene.latch(view, FrameId(1), &mut effects) else {
        panic!("a list");
    };
    assert!(effects.list_full());
    assert_eq!(list.entries().len(), ENTRIES_PER_LIST);
    assert_eq!(
        list.entries().first().map(|entry| entry.node),
        Some(fills[16])
    );
    assert_eq!(
        list.entries().last().map(|entry| entry.node),
        fills.last().copied()
    );
    give_back(&mut stage.scene, list);
}
