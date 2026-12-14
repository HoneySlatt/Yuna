//! Captures (ADR-0133): a view's filter blanks the windows never captured and leaves the cursors
//! out at its consumer's choice, keeps its own colour steps and target, and copies its output's
//! image when it would draw the same; the cursors in front are never left out of a full list.

use yuna_colour::description::NamedPrimaries;
use yuna_colour::steps::{BlendFormat, BlendTarget, ChannelGains, FinalSteps};
use yuna_scene::{
    Colour, Content, ENTRIES_PER_LIST, Effects, Filter, Latch, NodeId, Owner, RenderList, ViewId,
    ZOrder,
};
use yuna_types::{FrameId, Rect, Size};

use crate::common::{
    self, Stage, config, damage_rects, entry_of, give_back, latch, latch_and_return,
    latch_unchanged, pixels,
};

/// What a capture draws in place of a node never captured.
const BLACK: Colour = Colour {
    red: 0.0,
    green: 0.0,
    blue: 0.0,
    alpha: 1.0,
};

/// A capture's filter: windows never captured blanked, cursors as given.
fn capture_filter(cursors: bool) -> Filter {
    Filter {
        blank_never_captured: true,
        cursors,
    }
}

/// A view of the stage's root, 1,000 by 1,000 pixels at scale 1, with `filter`, copying `copies`.
fn view_with(stage: &mut Stage, filter: Filter, copies: Option<ViewId>) -> ViewId {
    let mut config = config(stage.root, 1_000, 1_000, 120);
    config.filter = filter;
    config.copies = copies;
    stage.scene.add_view(config).expect("a view")
}

/// A window's group at `place`, snapping its corner, holding one surface of its size showing
/// buffer `buffer`.
fn window(stage: &mut Stage, place: Rect, buffer: u64) -> (NodeId, NodeId) {
    let root = stage.root;
    let group = stage.group(root, place);
    stage.batch.set_snaps_corner(group, true);
    let surface = stage.surface(
        group,
        Rect::new(0.0, 0.0, place.w, place.h),
        buffer,
        (place.w as u32, place.h as u32),
    );
    (group, surface)
}

/// A group of Yuna's own under the root at `place`, in front of what is there.
fn yuna_group(stage: &mut Stage, place: Rect) -> NodeId {
    let node = stage.scene.new_node_id(Owner::Yuna);
    stage
        .batch
        .create_group(node, Some(stage.root), ZOrder::Top);
    stage.place(node, place);
    node
}

/// Whether `list` draws `node` as an opaque black fill whose visible region is `visible`.
fn is_blank(list: &RenderList, node: NodeId, visible: yuna_types::PixelRect) -> bool {
    entry_of(list, node).is_some_and(|entry| {
        entry.content == Content::Fill(BLACK) && entry.opaque && entry.visible == visible
    })
}

#[test]
fn a_capture_blanks_a_never_captured_window_and_draws_nothing_below_it() {
    let mut stage = Stage::new();
    let (window, surface) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let capture = view_with(&mut stage, capture_filter(true), None);

    let shown = latch(&mut stage.scene, output, 1);
    assert!(entry_of(&shown, surface).is_some(), "the output shows it");
    assert!(entry_of(&shown, window).is_none(), "and no blank");
    give_back(&mut stage.scene, shown);

    let captured = latch(&mut stage.scene, capture, 1);
    assert!(entry_of(&captured, surface).is_none(), "nothing below it");
    assert!(
        is_blank(&captured, window, pixels(100, 100, 200, 100)),
        "a black fill in its place: {:?}",
        captured.entries()
    );
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_change_inside_a_never_captured_window_damages_nothing_in_a_capture() {
    let mut stage = Stage::new();
    let (window, surface) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let capture = view_with(&mut stage, capture_filter(true), None);
    latch_and_return(&mut stage.scene, output, 1);
    latch_and_return(&mut stage.scene, capture, 1);

    stage.batch.damage_surface(
        surface,
        2,
        &[yuna_types::BufferRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        }],
    );
    stage.apply();
    let shown = latch(&mut stage.scene, output, 2);
    assert!(
        !damage_rects(&shown).is_empty(),
        "the output shows the change"
    );
    give_back(&mut stage.scene, shown);
    latch_unchanged(&mut stage.scene, capture);
}

#[test]
fn a_never_captured_window_moved_moves_its_blank() {
    let mut stage = Stage::new();
    let (window, _) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let capture = view_with(&mut stage, capture_filter(true), None);
    latch_and_return(&mut stage.scene, capture, 1);

    stage.place(window, Rect::new(500.0, 400.0, 200.0, 100.0));
    stage.apply();
    let moved = latch(&mut stage.scene, capture, 2);
    assert!(is_blank(&moved, window, pixels(500, 400, 200, 100)));
    let damage = damage_rects(&moved);
    for (x, y) in [(100, 100), (299, 199), (500, 400), (699, 499)] {
        assert!(
            common::in_rects(&damage, x, y),
            "its old and new places damaged: {damage:?}"
        );
    }
    give_back(&mut stage.scene, moved);
}

#[test]
fn a_never_captured_surface_is_blanked_alone() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = stage.group(root, Rect::new(0.0, 0.0, 400.0, 100.0));
    let left = stage.surface(window, Rect::new(0.0, 0.0, 200.0, 100.0), 1, (200, 100));
    let right = stage.surface(window, Rect::new(200.0, 0.0, 200.0, 100.0), 2, (200, 100));
    stage.batch.set_never_captured(right, true);
    stage.apply();
    let capture = view_with(&mut stage, capture_filter(true), None);

    let list = latch(&mut stage.scene, capture, 1);
    assert!(
        entry_of(&list, left).is_some_and(|entry| matches!(entry.content, Content::Buffer { .. }))
    );
    assert!(is_blank(&list, right, pixels(200, 0, 200, 100)));
    give_back(&mut stage.scene, list);
}

#[test]
fn a_window_no_longer_never_captured_shows_again_in_a_capture() {
    let mut stage = Stage::new();
    let (window, surface) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let capture = view_with(&mut stage, capture_filter(true), None);
    latch_and_return(&mut stage.scene, capture, 1);

    stage.batch.set_never_captured(window, false);
    stage.apply();
    let list = latch(&mut stage.scene, capture, 2);
    assert!(entry_of(&list, surface).is_some());
    assert!(entry_of(&list, window).is_none());
    assert!(common::in_rects(&damage_rects(&list), 150, 150));
    give_back(&mut stage.scene, list);
}

#[test]
fn a_capture_without_cursors_leaves_them_and_drag_icons_out() {
    let mut stage = Stage::new();
    let cursors = yuna_group(&mut stage, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    let pointer = stage.surface(cursors, Rect::new(40.0, 40.0, 24.0, 24.0), 9, (24, 24));
    stage.batch.set_cursor(cursors, true);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let without = view_with(&mut stage, capture_filter(false), None);
    let with = view_with(&mut stage, capture_filter(true), None);

    for (view, drawn) in [(output, true), (without, false), (with, true)] {
        let list = latch(&mut stage.scene, view, 1);
        assert_eq!(entry_of(&list, pointer).is_some(), drawn);
        give_back(&mut stage.scene, list);
    }
}

#[test]
fn a_capture_keeps_its_own_steps_and_target() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let mut output_config = config(stage.root, 100, 100, 120);
    output_config.steps = FinalSteps {
        night_light: ChannelGains::new([1.0, 0.8, 0.6]),
        ..FinalSteps::NONE
    };
    output_config.target = BlendTarget::new(
        NamedPrimaries::Bt2020.chromaticities(),
        BlendFormat::Float16,
        16,
    )
    .expect("an HDR target");
    let output = stage.scene.add_view(output_config).expect("an output");
    // An SDR capture of the HDR output, its night light kept out.
    let mut capture_config = config(stage.root, 100, 100, 120);
    capture_config.filter = capture_filter(true);
    capture_config.copies = Some(output);
    let capture = stage.scene.add_view(capture_config).expect("a capture");

    latch_and_return(&mut stage.scene, output, 1);
    let list = latch(&mut stage.scene, capture, 1);
    assert_eq!(*list.steps(), FinalSteps::NONE);
    assert_eq!(list.target(), common::target());
    assert_eq!(list.copy_of(), None, "its colour differs: it draws");
    give_back(&mut stage.scene, list);
}

/// A scene of one window and the cursors' group, with an output view and a capture of it that
/// copies it, its filter given.
fn copying(filter: Filter) -> (Stage, ViewId, ViewId, NodeId) {
    let mut stage = Stage::new();
    let (window, _) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let capture = view_with(&mut stage, filter, Some(output));
    (stage, output, capture, window)
}

#[test]
fn a_capture_that_would_draw_its_outputs_image_names_it_to_copy() {
    let (mut stage, output, capture, _) = copying(capture_filter(true));
    let shown = latch(&mut stage.scene, output, 7);
    let captured = latch(&mut stage.scene, capture, 3);
    assert_eq!(captured.copy_of(), Some((output, FrameId(7))));
    assert_eq!(captured.entries(), shown.entries(), "the same entries");
    give_back(&mut stage.scene, shown);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_names_its_outputs_last_list_when_the_output_found_nothing_changed() {
    let (mut stage, output, capture, _) = copying(capture_filter(true));
    latch_and_return(&mut stage.scene, output, 7);
    // A change off every view: the output walks and finds nothing changed; its image is still
    // frame 7's.
    stage.fill(stage.root, Rect::new(5_000.0, 5_000.0, 10.0, 10.0));
    stage.apply();
    latch_unchanged(&mut stage.scene, output);
    let captured = latch(&mut stage.scene, capture, 1);
    assert_eq!(captured.copy_of(), Some((output, FrameId(7))));
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_draws_itself_when_its_filter_blanks_what_the_output_shows() {
    let (mut stage, output, capture, window) = copying(capture_filter(true));
    stage.batch.set_never_captured(window, true);
    stage.apply();
    latch_and_return(&mut stage.scene, output, 7);
    let captured = latch(&mut stage.scene, capture, 1);
    assert_eq!(captured.copy_of(), None);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_draws_itself_when_it_leaves_out_a_cursor_the_output_shows() {
    let (mut stage, output, capture, _) = copying(capture_filter(false));
    let cursors = yuna_group(&mut stage, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.surface(cursors, Rect::new(40.0, 40.0, 24.0, 24.0), 9, (24, 24));
    stage.batch.set_cursor(cursors, true);
    stage.apply();
    latch_and_return(&mut stage.scene, output, 7);
    let captured = latch(&mut stage.scene, capture, 1);
    assert_eq!(captured.copy_of(), None);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_draws_itself_when_its_output_has_not_latched_since_the_scene_changed() {
    let (mut stage, output, capture, window) = copying(capture_filter(true));
    latch_and_return(&mut stage.scene, output, 7);
    latch_and_return(&mut stage.scene, capture, 1);
    stage.place(window, Rect::new(300.0, 300.0, 200.0, 100.0));
    stage.apply();
    let captured = latch(&mut stage.scene, capture, 2);
    assert_eq!(
        captured.copy_of(),
        None,
        "frame 7 shows the window elsewhere"
    );
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_draws_itself_when_its_mapping_differs_from_its_outputs() {
    let mut stage = Stage::new();
    window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let mut config = config(stage.root, 1_000, 1_000, 180);
    config.filter = capture_filter(true);
    config.copies = Some(output);
    let capture = stage.scene.add_view(config).expect("a capture");
    latch_and_return(&mut stage.scene, output, 7);
    let captured = latch(&mut stage.scene, capture, 1);
    assert_eq!(captured.copy_of(), None);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_of_a_removed_output_draws_itself() {
    let (mut stage, output, capture, _) = copying(capture_filter(true));
    latch_and_return(&mut stage.scene, output, 7);
    stage.scene.remove_view(output).expect("removed");
    let captured = latch(&mut stage.scene, capture, 1);
    assert_eq!(captured.copy_of(), None);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_capture_keeps_its_own_damage_when_it_latches_less_often_than_its_output() {
    let (mut stage, output, capture, window) = copying(capture_filter(true));
    latch_and_return(&mut stage.scene, output, 1);
    latch_and_return(&mut stage.scene, capture, 1);
    // Two output frames; the capture latches once, after both.
    stage.place(window, Rect::new(400.0, 100.0, 200.0, 100.0));
    stage.apply();
    latch_and_return(&mut stage.scene, output, 2);
    stage.place(window, Rect::new(700.0, 100.0, 200.0, 100.0));
    stage.apply();
    let shown = latch(&mut stage.scene, output, 3);
    let captured = latch(&mut stage.scene, capture, 2);
    assert_eq!(captured.copy_of(), Some((output, FrameId(3))));
    let damage = damage_rects(&captured);
    for x in [100, 299, 700, 899] {
        assert!(
            common::in_rects(&damage, x, 150),
            "from its own last list, at the first place, to the last: {damage:?}"
        );
    }
    assert!(
        !common::in_rects(&damage_rects(&shown), 100, 150),
        "the output's damage starts from its frame 2"
    );
    give_back(&mut stage.scene, shown);
    give_back(&mut stage.scene, captured);
}

#[test]
fn a_cursor_in_front_is_kept_when_a_list_is_full() {
    let mut stage = Stage::new();
    let root = stage.root;
    for _ in 0..ENTRIES_PER_LIST + 16 {
        let node = stage.id();
        stage.batch.create_fill(node, Some(root), ZOrder::Top);
        stage.batch.set_size(node, Size { w: 1.0, h: 1.0 });
        stage.batch.set_colour(node, common::WHITE);
    }
    let cursors = yuna_group(&mut stage, Rect::new(0.0, 0.0, 4.0, 4.0));
    let pointer = stage.surface(cursors, Rect::new(0.0, 0.0, 2.0, 2.0), 9, (2, 2));
    stage.batch.set_cursor(cursors, true);
    stage.apply();
    let view = stage.view(4, 4, 120);
    let mut effects = Effects::new();
    let Ok(Latch::List(list)) = stage.scene.latch(view, FrameId(1), &mut effects) else {
        panic!("a list");
    };
    assert!(effects.list_full());
    assert_eq!(
        list.entries().last().map(|entry| entry.node),
        Some(pointer),
        "the cursor, in front"
    );
    give_back(&mut stage.scene, list);
}

/// The filter is part of a view's configuration: the same scene in two views of different
/// filters, side by side, each latched on its own.
#[test]
fn two_captures_of_one_output_filter_on_their_own() {
    let mut stage = Stage::new();
    let (window, surface) = window(&mut stage, Rect::new(0.0, 0.0, 100.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let blanking = view_with(&mut stage, capture_filter(true), None);
    let showing = view_with(
        &mut stage,
        Filter {
            blank_never_captured: false,
            cursors: false,
        },
        None,
    );
    let first = latch(&mut stage.scene, blanking, 1);
    let second = latch(&mut stage.scene, showing, 1);
    assert!(is_blank(&first, window, pixels(0, 0, 100, 100)));
    assert!(entry_of(&second, surface).is_some());
    give_back(&mut stage.scene, first);
    give_back(&mut stage.scene, second);
}

/// What a capture of the stage's root, at its output's mapping, size and colours but for what
/// `change` makes of its configuration, names to copy once the output latched frame 7, none when
/// it would not draw the output's image; and the output. `change` is given the window's group.
fn copy_of_a_capture_changed(
    change: impl FnOnce(&mut yuna_scene::ViewConfig, NodeId),
) -> (Option<(ViewId, FrameId)>, ViewId) {
    let mut stage = Stage::new();
    let (window, _) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.apply();
    let output = view_with(&mut stage, Filter::OUTPUT, None);
    let mut capture = config(stage.root, 1_000, 1_000, 120);
    capture.copies = Some(output);
    change(&mut capture, window);
    let capture = stage.scene.add_view(capture).expect("a capture");
    latch_and_return(&mut stage.scene, output, 7);
    let list = latch(&mut stage.scene, capture, 1);
    let copy = list.copy_of();
    give_back(&mut stage.scene, list);
    (copy, output)
}

#[test]
fn a_capture_unchanged_from_its_output_names_its_frame_to_copy() {
    let (copy, output) = copy_of_a_capture_changed(|_, _| {});
    assert_eq!(copy, Some((output, FrameId(7))));
}

#[test]
fn a_capture_at_another_origin_draws_itself() {
    let (copy, _) = copy_of_a_capture_changed(|capture, _| {
        capture.origin = yuna_types::Point { x: 50.0, y: 0.0 };
    });
    assert_eq!(copy, None);
}

#[test]
fn a_capture_of_another_root_draws_itself() {
    let (copy, _) = copy_of_a_capture_changed(|capture, window| capture.root = window);
    assert_eq!(copy, None);
}

#[test]
fn a_capture_turned_otherwise_draws_itself() {
    // A half turn keeps the view's size: only the transform differs.
    let (copy, _) = copy_of_a_capture_changed(|capture, _| {
        capture.transform = yuna_types::Transform::Rotate180;
    });
    assert_eq!(copy, None);
}

#[test]
fn a_capture_with_another_target_alone_draws_itself() {
    let hdr = BlendTarget::new(
        NamedPrimaries::Bt2020.chromaticities(),
        BlendFormat::Float16,
        16,
    )
    .expect("an HDR target");
    let (copy, _) = copy_of_a_capture_changed(|capture, _| capture.target = hdr);
    assert_eq!(copy, None);
}

#[test]
fn a_capture_of_a_view_that_left_something_out_draws_itself() {
    let mut stage = Stage::new();
    let (window, surface) = window(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    // The view copied blanks the window; the one copying shows it, its filter an output's.
    let blanking = view_with(&mut stage, capture_filter(true), None);
    let showing = view_with(&mut stage, Filter::OUTPUT, Some(blanking));
    latch_and_return(&mut stage.scene, blanking, 7);
    let list = latch(&mut stage.scene, showing, 1);
    assert_eq!(list.copy_of(), None, "frame 7 holds a blank");
    assert!(entry_of(&list, surface).is_some(), "it draws the window");
    give_back(&mut stage.scene, list);
}

#[test]
fn a_cursor_left_out_leaves_nothing_in_its_place() {
    let mut stage = Stage::new();
    let (_, surface) = window(&mut stage, Rect::new(300.0, 300.0, 200.0, 100.0), 1);
    let cursors = yuna_group(&mut stage, Rect::new(0.0, 0.0, 100.0, 100.0));
    let pointer = stage.surface(cursors, Rect::new(40.0, 40.0, 24.0, 24.0), 9, (24, 24));
    stage.batch.set_cursor(cursors, true);
    stage.apply();
    let capture = view_with(&mut stage, capture_filter(false), None);
    let list = latch(&mut stage.scene, capture, 1);
    assert!(
        entry_of(&list, cursors).is_none(),
        "no blank of the cursors"
    );
    assert!(entry_of(&list, pointer).is_none(), "no pointer");
    for entry in list.entries() {
        let place = entry.visible;
        assert!(
            place.x >= 100 || place.y >= 100 || place.width == 0 || place.height == 0,
            "nothing drawn where the cursors' group lies: {entry:?}"
        );
    }
    assert!(entry_of(&list, surface).is_some(), "the window is drawn");
    give_back(&mut stage.scene, list);
}

#[test]
fn a_change_behind_a_blank_damages_nothing() {
    let mut stage = Stage::new();
    let root = stage.root;
    let behind = stage.surface(root, Rect::new(100.0, 100.0, 200.0, 100.0), 3, (200, 100));
    let (window, _) = window(&mut stage, Rect::new(50.0, 50.0, 400.0, 300.0), 1);
    stage.batch.set_never_captured(window, true);
    stage.apply();
    let capture = view_with(&mut stage, capture_filter(true), None);
    latch_and_return(&mut stage.scene, capture, 1);

    stage.batch.damage_surface(
        behind,
        2,
        &[yuna_types::BufferRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        }],
    );
    stage.apply();
    latch_unchanged(&mut stage.scene, capture);
}

#[test]
fn a_window_inside_a_never_captured_group_is_blanked_in_its_own_capture() {
    let mut stage = Stage::new();
    let root = stage.root;
    let private = stage.group(root, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.batch.set_never_captured(private, true);
    let window = stage.group(private, Rect::new(100.0, 100.0, 200.0, 100.0));
    stage.batch.set_snaps_corner(window, true);
    let surface = stage.surface(window, Rect::new(0.0, 0.0, 200.0, 100.0), 1, (200, 100));
    stage.apply();
    let mut capture = config(window, 200, 100, 120);
    capture.filter = capture_filter(true);
    let capture = stage.scene.add_view(capture).expect("the window's capture");
    let picture = stage
        .scene
        .add_view(config(window, 200, 100, 120))
        .expect("the window's picture in picture");

    let list = latch(&mut stage.scene, capture, 1);
    assert!(entry_of(&list, surface).is_none(), "nothing of the window");
    assert!(
        is_blank(&list, window, pixels(0, 0, 200, 100)),
        "a blank in its place: {:?}",
        list.entries()
    );
    give_back(&mut stage.scene, list);
    let shown = latch(&mut stage.scene, picture, 1);
    assert!(
        entry_of(&shown, surface).is_some(),
        "a view whose filter acts on no mark shows it"
    );
    give_back(&mut stage.scene, shown);

    // The group no longer never captured: the capture finds the window by comparison.
    stage.batch.set_never_captured(private, false);
    stage.apply();
    let list = latch(&mut stage.scene, capture, 2);
    assert!(entry_of(&list, surface).is_some());
    assert!(entry_of(&list, window).is_none());
    assert!(common::in_rects(&damage_rects(&list), 100, 50));
    give_back(&mut stage.scene, list);
}

#[test]
fn a_view_rooted_inside_the_cursors_group_draws_nothing_when_its_filter_leaves_cursors_out() {
    let mut stage = Stage::new();
    let cursors = yuna_group(&mut stage, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.batch.set_cursor(cursors, true);
    let icon = stage.scene.new_node_id(Owner::Yuna);
    stage.batch.create_group(icon, Some(cursors), ZOrder::Top);
    stage.place(icon, Rect::new(40.0, 40.0, 24.0, 24.0));
    let drawn = stage.surface(icon, Rect::new(0.0, 0.0, 24.0, 24.0), 9, (24, 24));
    stage.apply();
    for (cursors, shown) in [(false, false), (true, true)] {
        let mut view = config(icon, 24, 24, 120);
        view.filter = capture_filter(cursors);
        let view = stage.scene.add_view(view).expect("a view of the drag icon");
        let list = latch(&mut stage.scene, view, 1);
        assert_eq!(entry_of(&list, drawn).is_some(), shown);
        if !shown {
            assert!(list.entries().is_empty(), "{:?}", list.entries());
        }
        give_back(&mut stage.scene, list);
    }
}
