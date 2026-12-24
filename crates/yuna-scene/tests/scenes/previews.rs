//! Previews (ADR-0198, ADR-0202): the live window drawn again, its changes with it, stretched to
//! any size; exactly the window at its place; no buffer held; one level, so that no preview draws
//! itself; and its window's marks kept.

use yuna_scene::{
    Content, ENTRIES_PER_LIST, Effects, GROUP_DEPTH, Latch, NodeId, Owner, RenderList, Through,
    Upload, ZOrder,
};
use yuna_types::{BufferId, BufferRect, FrameId, PixelRect, Rect, Size};

use crate::common::{
    self, Look, Stage, Window, capture_filter, config, damage_rects, entries_direct,
    entries_through, give_back, latch, latch_and_return, latch_unchanged, look, pixels, view_with,
};

/// Writes a preview of `window` at `place` under the root, in front of what is there.
fn preview_of(stage: &mut Stage, window: NodeId, place: Rect) -> NodeId {
    let node = stage.scene.new_node_id(Owner::Yuna);
    let root = stage.root;
    stage
        .batch
        .create_preview(node, Some(root), ZOrder::Top, window);
    stage.place(node, place);
    node
}

/// A window at `place`, one surface of its size showing buffer 1, a pixel for each unit.
fn plain_window(stage: &mut Stage, place: Rect) -> (NodeId, NodeId) {
    let root = stage.root;
    let group = stage.group(root, place);
    stage.batch.set_snaps_corner(group, true);
    let size = (place.w as u32, place.h as u32);
    let surface = stage.surface(group, Rect::new(0.0, 0.0, place.w, place.h), 1, size);
    (group, surface)
}

/// The damage of `list` since its view's last, left to right, then top to bottom.
fn damage_of(list: &RenderList) -> Vec<PixelRect> {
    let mut damage = damage_rects(list);
    damage.sort_by_key(|rect| (rect.x, rect.y));
    damage
}

/// How the entries of `list` drawn through `node` look.
fn looks(list: &RenderList, node: NodeId) -> Vec<Look> {
    entries_through(list, node).iter().map(look).collect()
}

#[test]
fn a_preview_at_its_windows_place_draws_it_exactly_at_1_1_25_and_1_5() {
    for count in [120, 150, 180] {
        for x11 in [false, true] {
            let mut stage = Stage::new();
            let Window {
                group,
                place,
                surface,
                ..
            } = stage.window(x11);
            let preview = preview_of(&mut stage, group, place);
            stage.apply();
            let view = stage.view(400, 400, count);
            for frame in 1..=2 {
                let list = latch(&mut stage.scene, view, frame);
                let window: Vec<_> = entries_direct(&list).into_iter().map(look).collect();
                assert_eq!(window.len(), 4);
                assert_eq!(looks(&list, preview), window, "at {count} 120ths");
                give_back(&mut stage.scene, list);
                // The window changes, and its preview with it.
                stage.place(surface, Rect::new(-3.7, 2.9, 71.3, 44.4));
                stage.apply();
            }
        }
    }
}

#[test]
fn a_commit_in_a_window_damages_its_preview_where_it_lands_there() {
    let mut stage = Stage::new();
    let (window, surface) = plain_window(&mut stage, Rect::new(0.0, 0.0, 200.0, 100.0));
    let preview = preview_of(&mut stage, window, Rect::new(300.0, 0.0, 100.0, 50.0));
    stage.apply();
    let view = stage.view(400, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    let changed = BufferRect {
        x: 100,
        y: 40,
        width: 20,
        height: 10,
    };
    stage.batch.damage_surface(surface, 2, &[changed]);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    // As it is in the window; at half its size, with the pixel around it a filter may reach, in
    // the preview.
    let damage = damage_of(&list);
    assert_eq!(damage.len(), 2, "{damage:?}");
    assert!(common::contains(&damage[0], 100, 40));
    assert!(damage[0].width <= 22 && damage[0].height <= 12);
    assert!(common::contains(&damage[1], 350, 20));
    assert!(common::contains(&damage[1], 359, 24));
    assert!(damage[1].width <= 12 && damage[1].height <= 7);
    // Each of its two entries carries its upload.
    let entry = &entries_through(&list, preview)[0];
    assert!(matches!(list.upload(entry, 1), Upload::Rect(rect) if rect == changed));
    give_back(&mut stage.scene, list);
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_preview_holds_no_buffer_and_draws_nothing_once_its_window_is_gone() {
    let mut stage = Stage::new();
    let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 20.0, 10.0));
    let preview = preview_of(&mut stage, window, Rect::new(30.0, 0.0, 20.0, 10.0));
    stage.apply();
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1, "the window's");
    let view = stage.view(100, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(
        stage.scene.buffer_uses(BufferId(1)),
        3,
        "and one for each entry of the list out"
    );
    stage.batch.destroy(window);
    stage.apply();
    assert_eq!(stage.effects.released(), []);
    assert_eq!(give_back(&mut stage.scene, list), [BufferId(1)]);
    let list = latch(&mut stage.scene, view, 2);
    assert!(list.entries().is_empty());
    let places = [pixels(0, 0, 20, 10), pixels(30, 0, 20, 10)];
    assert_eq!(damage_of(&list), places, "the window's and its preview's");
    give_back(&mut stage.scene, list);
    // A window that takes the place of the one gone is another.
    plain_window(&mut stage, Rect::new(60.0, 0.0, 20.0, 10.0));
    stage.apply();
    let list = latch(&mut stage.scene, view, 3);
    assert!(entries_through(&list, preview).is_empty());
}

#[test]
fn a_window_moved_past_the_depth_bound_or_under_an_id_past_one_leaves_its_preview_empty() {
    let mut stage = Stage::new();
    let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 20.0, 10.0));
    let preview = preview_of(&mut stage, window, Rect::new(30.0, 0.0, 20.0, 10.0));
    let mut deepest = stage.root;
    for _ in 0..GROUP_DEPTH {
        deepest = stage.group(deepest, Rect::new(0.0, 0.0, 100.0, 100.0));
    }
    stage.apply();
    let view = stage.view(100, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(entries_through(&list, preview).len(), 1);
    give_back(&mut stage.scene, list);
    let batch = &mut stage.batch;
    batch.move_node(window, Some(deepest), ZOrder::Top);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert!(list.entries().is_empty());
}

#[test]
fn several_previews_of_one_window_each_keep_their_own_record() {
    let mut stage = Stage::new();
    let (window, surface) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
    let first = preview_of(&mut stage, window, Rect::new(50.0, 0.0, 20.0, 10.0));
    let second = preview_of(&mut stage, window, Rect::new(80.0, 0.0, 10.0, 5.0));
    stage.apply();
    let view = stage.view(100, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    let through: Vec<_> = list.throughs().iter().map(|run| run.through).collect();
    assert_eq!(through, [Through::Preview(first), Through::Preview(second)]);
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [surface; 3]);
    give_back(&mut stage.scene, list);
    // One moved: the others damage nothing.
    stage.place(second, Rect::new(80.0, 10.0, 10.0, 5.0));
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(
        damage_of(&list),
        [pixels(80, 0, 10, 5), pixels(80, 10, 10, 5)]
    );
    give_back(&mut stage.scene, list);
    // One gone: only its place.
    stage.batch.destroy(first);
    stage.apply();
    let list = latch(&mut stage.scene, view, 3);
    assert_eq!(damage_rects(&list), [pixels(50, 0, 20, 10)]);
    give_back(&mut stage.scene, list);
    // The window out of the view: its previews stay as they are.
    stage.place(window, Rect::new(500.0, 0.0, 40.0, 20.0));
    stage.apply();
    let list = latch(&mut stage.scene, view, 4);
    assert_eq!(damage_rects(&list), [pixels(0, 0, 40, 20)]);
    assert_eq!(entries_through(&list, second).len(), 1);
}

#[test]
fn a_window_moves_and_restacks_without_its_preview_changing() {
    let mut stage = Stage::new();
    let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
    plain_window(&mut stage, Rect::new(10.0, 0.0, 40.0, 20.0));
    let preview = preview_of(&mut stage, window, Rect::new(60.0, 0.0, 20.0, 10.0));
    stage.apply();
    let config = config(preview, 40, 40, 120);
    let view = stage.scene.add_view(config).expect("a view");
    latch_and_return(&mut stage.scene, view, 1);
    stage.place(window, Rect::new(5.5, 3.25, 40.0, 20.0));
    let root = stage.root;
    stage.batch.move_node(window, Some(root), ZOrder::Top);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_preview_draws_no_snapshot_and_no_preview_and_never_itself() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let (window, surface) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
    // In the window: a snapshot and a preview of it. Beside it: a preview of the root, which holds
    // everything, itself too.
    let snapshot = stage.id();
    let inner = stage.id();
    let batch = &mut stage.batch;
    batch.create_snapshot(snapshot, Some(window), ZOrder::Top, window);
    batch.create_preview(inner, Some(window), ZOrder::Top, window);
    stage.place(snapshot, Rect::new(0.0, 0.0, 10.0, 5.0));
    stage.place(inner, Rect::new(20.0, 0.0, 10.0, 5.0));
    let outer = preview_of(&mut stage, root, Rect::new(50.0, 0.0, 10_000.0, 10_000.0));
    stage.apply();
    let view = stage.view(200, 40, 120);
    let list = latch(&mut stage.scene, view, 1);
    let through: Vec<_> = (list.throughs().iter())
        .map(|run| (run.through, run.entries.len()))
        .collect();
    assert_eq!(
        through,
        [
            (Through::Snapshot(snapshot), 1),
            (Through::Preview(inner), 1),
            (Through::Preview(outer), 1),
        ]
    );
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [surface; 4]);
}

#[test]
fn a_capture_blanks_the_preview_of_a_window_it_blanks_from_the_marks_next_change() {
    // The mark on the window, or on a group that holds it.
    for above in [false, true] {
        let mut stage = Stage::new();
        let root = stage.root;
        let workspace = stage.group(root, Rect::new(0.0, 0.0, 400.0, 400.0));
        let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
        let batch = &mut stage.batch;
        batch.move_node(window, Some(workspace), ZOrder::Top);
        let preview = preview_of(&mut stage, window, Rect::new(100.0, 0.0, 20.0, 10.0));
        stage.apply();
        let output = stage.view(1_000, 1_000, 120);
        let capture = view_with(&mut stage, capture_filter(false), Some(output));
        latch_and_return(&mut stage.scene, output, 1);
        let list = latch(&mut stage.scene, capture, 1);
        assert_eq!(list.copy_of(), Some((output, FrameId(1))));
        give_back(&mut stage.scene, list);

        let marked = if above { workspace } else { window };
        stage.batch.set_never_captured(marked, true);
        stage.apply();
        latch_unchanged(&mut stage.scene, output);
        let list = latch(&mut stage.scene, capture, 2);
        assert!(list.throughs().is_empty());
        assert_eq!(list.copy_of(), None);
        let blank = common::entry_of(&list, preview).expect("in its own name");
        assert_eq!(blank.content, Content::Fill(common::BLACK));
        assert_eq!(blank.visible, pixels(100, 0, 20, 10));
        give_back(&mut stage.scene, list);

        stage.batch.set_never_captured(marked, false);
        stage.apply();
        let list = latch(&mut stage.scene, capture, 3);
        assert_eq!(entries_through(&list, preview).len(), 1, "live again");
    }
}

#[test]
fn a_capture_leaves_out_the_preview_of_a_cursor() {
    let mut stage = Stage::new();
    let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
    stage.batch.set_cursor(window, true);
    preview_of(&mut stage, window, Rect::new(100.0, 0.0, 20.0, 10.0));
    stage.apply();
    let output = stage.view(1_000, 1_000, 120);
    let capture = view_with(&mut stage, capture_filter(false), Some(output));
    let list = latch(&mut stage.scene, capture, 1);
    assert!(list.entries().is_empty());
    assert_eq!(list.copy_of(), None);
}

#[test]
fn a_preview_of_a_window_of_no_size_draws_nothing_until_it_has_one() {
    let mut stage = Stage::new();
    let (window, _) = plain_window(&mut stage, Rect::new(0.0, 0.0, 40.0, 20.0));
    let preview = preview_of(&mut stage, window, Rect::new(100.0, 0.0, 20.0, 10.0));
    stage.batch.set_size(window, Size { w: 0.0, h: 20.0 });
    stage.apply();
    let view = stage.view(200, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert!(list.entries().is_empty());
    give_back(&mut stage.scene, list);
    // So small that its stretch has no figure.
    let tiny = Size {
        w: f64::MIN_POSITIVE,
        h: 20.0,
    };
    stage.batch.set_size(window, tiny);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    stage.batch.set_size(window, Size { w: 40.0, h: 20.0 });
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(
        entries_through(&list, preview)[0].visible,
        pixels(100, 0, 20, 10)
    );
}

#[test]
fn a_list_full_inside_a_preview_says_so_and_keeps_what_it_drew() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let held = ENTRIES_PER_LIST / 2 + 1;
    for _ in 0..held {
        stage.fill(window, Rect::new(0.0, 0.0, 100.0, 100.0));
    }
    let preview = preview_of(&mut stage, window, Rect::new(100.0, 0.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(200, 100, 120);
    let mut effects = Effects::new();
    let latched = stage.scene.latch(view, FrameId(1), &mut effects);
    let Ok(Latch::List(list)) = latched else {
        panic!("expected a list, got {latched:?}");
    };
    assert!(effects.list_full());
    assert_eq!(list.entries().len(), ENTRIES_PER_LIST);
    // The walk goes front to back: the preview whole, then what fits of the window behind it.
    assert_eq!(entries_through(&list, preview).len(), held);
    let [run] = list.throughs() else {
        panic!("one run");
    };
    assert_eq!(run.entries.end, ENTRIES_PER_LIST);
}
