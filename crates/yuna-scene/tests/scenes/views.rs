//! Views rooted at a window (ADR-0133): a window's capture or picture in picture sees its root in
//! the root's own space; a view's configuration changes in place.

use yuna_scene::{Damage, ViewConfig, ViewRefusal};
use yuna_types::{FrameId, Rect};

use crate::common::{
    Stage, config, damage_rects, entry_of, give_back, in_rects, latch, latch_and_return,
    latch_unchanged, pixels,
};

/// A window's group at `place`, snapping its corner, with a surface of its size and a popup in a
/// group of its own beside it, as the core puts one.
fn window_and_popup(
    stage: &mut Stage,
    place: Rect,
) -> (yuna_scene::NodeId, yuna_scene::NodeId, yuna_scene::NodeId) {
    let root = stage.root;
    let window = stage.group(root, place);
    stage.batch.set_snaps_corner(window, true);
    let surface = stage.surface(
        window,
        Rect::new(0.0, 0.0, place.w, place.h),
        1,
        (place.w as u32, place.h as u32),
    );
    let popup_group = stage.group(root, Rect::new(place.x + 20.0, place.y + 20.0, 50.0, 50.0));
    let popup = stage.surface(popup_group, Rect::new(0.0, 0.0, 50.0, 50.0), 2, (50, 50));
    (window, surface, popup)
}

fn rooted_at(
    stage: &mut Stage,
    root: yuna_scene::NodeId,
    width: u32,
    height: u32,
) -> yuna_scene::ViewId {
    let config = ViewConfig {
        root,
        ..config(stage.root, width, height, 120)
    };
    stage
        .scene
        .add_view(config)
        .expect("a view rooted at a window")
}

#[test]
fn a_view_rooted_at_a_window_shows_it_at_its_corner_without_its_popups() {
    let mut stage = Stage::new();
    let (window, surface, popup) =
        window_and_popup(&mut stage, Rect::new(500.0, 300.0, 200.0, 100.0));
    stage.apply();
    let view = rooted_at(&mut stage, window, 200, 100);
    let list = latch(&mut stage.scene, view, 1);
    let entry = entry_of(&list, surface).expect("its surface");
    assert_eq!(entry.visible, pixels(0, 0, 200, 100));
    assert!(entry_of(&list, popup).is_none(), "a popup in its own group");
    give_back(&mut stage.scene, list);
}

#[test]
fn a_window_moved_changes_nothing_in_a_view_rooted_at_it() {
    let mut stage = Stage::new();
    let (window, _, _) = window_and_popup(&mut stage, Rect::new(500.0, 300.0, 200.0, 100.0));
    stage.apply();
    let view = rooted_at(&mut stage, window, 200, 100);
    let output = stage.view(2_000, 2_000, 120);
    latch_and_return(&mut stage.scene, view, 1);
    latch_and_return(&mut stage.scene, output, 1);

    stage.place(window, Rect::new(900.5, 700.25, 200.0, 100.0));
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    let moved = latch(&mut stage.scene, output, 2);
    assert!(
        in_rects(&damage_rects(&moved), 950, 750),
        "the output sees it move"
    );
    give_back(&mut stage.scene, moved);
}

#[test]
fn a_view_rooted_at_a_group_at_a_fraction_places_it_at_its_corner_at_any_scale() {
    for count in [120, 150, 180] {
        let mut stage = Stage::new();
        let root = stage.root;
        let group = stage.group(root, Rect::new(10.5, 20.25, 100.0, 100.0));
        let fill = stage.fill(group, Rect::new(0.0, 0.0, 100.0, 100.0));
        stage.apply();
        let config = ViewConfig {
            root: group,
            ..config(stage.root, 300, 300, count)
        };
        let view = stage.scene.add_view(config).expect("a view");
        let list = latch(&mut stage.scene, view, 1);
        let entry = entry_of(&list, fill).expect("the fill");
        assert_eq!(
            (entry.visible.x, entry.visible.y),
            (0, 0),
            "at scale {count}/120"
        );
        give_back(&mut stage.scene, list);
    }
}

#[test]
fn a_views_origin_changed_finds_its_damage_by_comparison() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(100.0, 100.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(1_000, 1_000, 120);
    latch_and_return(&mut stage.scene, view, 1);

    let mut moved = *stage.scene.view_config(view).expect("the view");
    moved.origin = yuna_types::Point { x: 10.0, y: 0.0 };
    stage.scene.configure_view(view, moved).expect("configured");
    let list = latch(&mut stage.scene, view, 2);
    match list.damage(1) {
        Damage::Rects(rects) => {
            assert!(in_rects(rects, 90, 120) && in_rects(rects, 149, 120));
            assert!(!in_rects(rects, 500, 500), "only the fill's places");
        }
        Damage::Whole => panic!("an origin's change is found by comparison"),
    }
    give_back(&mut stage.scene, list);
}

#[test]
fn a_views_scale_changed_draws_it_whole() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(100.0, 100.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(1_000, 1_000, 120);
    latch_and_return(&mut stage.scene, view, 1);

    let mut scaled = *stage.scene.view_config(view).expect("the view");
    scaled.scale = crate::common::scale(180);
    stage
        .scene
        .configure_view(view, scaled)
        .expect("configured");
    assert_eq!(stage.scene.view_config(view), Some(&scaled));
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(list.damage(1), Damage::Whole);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_views_size_changed_draws_it_whole_at_its_new_size() {
    let mut stage = Stage::new();
    let (window, _, _) = window_and_popup(&mut stage, Rect::new(0.0, 0.0, 200.0, 100.0));
    stage.apply();
    let view = rooted_at(&mut stage, window, 200, 100);
    latch_and_return(&mut stage.scene, view, 1);

    stage.place(window, Rect::new(0.0, 0.0, 300.0, 100.0));
    stage.apply();
    let mut resized = *stage.scene.view_config(view).expect("the view");
    resized.width = 300;
    stage
        .scene
        .configure_view(view, resized)
        .expect("configured");
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(list.size(), (300, 100));
    assert_eq!(list.damage(1), Damage::Whole);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_view_configured_badly_or_unknown_is_refused_and_kept() {
    let mut stage = Stage::new();
    let view = stage.view(100, 100, 120);
    let before = *stage.scene.view_config(view).expect("the view");
    let mut bad = before;
    bad.width = 0;
    assert_eq!(
        stage.scene.configure_view(view, bad),
        Err(ViewRefusal::InvalidSize)
    );
    assert_eq!(stage.scene.view_config(view), Some(&before));

    stage.scene.remove_view(view).expect("removed");
    assert_eq!(
        stage.scene.configure_view(view, before),
        Err(ViewRefusal::UnknownView)
    );
}

#[test]
fn a_view_configured_with_lists_out_returns_them_as_latched() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(0.0, 0.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(100, 100, 120);
    let out = latch(&mut stage.scene, view, 1);
    let mut wider = *stage.scene.view_config(view).expect("the view");
    wider.width = 200;
    stage.scene.configure_view(view, wider).expect("configured");
    assert_eq!(
        out.size(),
        (100, 100),
        "a list out keeps what it was latched with"
    );
    assert_eq!(out.frame(), FrameId(1));
    give_back(&mut stage.scene, out);
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(list.size(), (200, 100));
    give_back(&mut stage.scene, list);
}

#[test]
fn a_window_raised_changes_nothing_in_a_view_rooted_at_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    let (window, _, _) = window_and_popup(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0));
    let other = stage.group(root, Rect::new(500.0, 100.0, 200.0, 100.0));
    stage.surface(other, Rect::new(0.0, 0.0, 200.0, 100.0), 3, (200, 100));
    stage.apply();
    let view = rooted_at(&mut stage, window, 200, 100);
    latch_and_return(&mut stage.scene, view, 1);

    stage
        .batch
        .move_node(window, Some(root), yuna_scene::ZOrder::Top);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_window_put_under_another_group_changes_nothing_in_a_view_rooted_at_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    let (window, _, _) = window_and_popup(&mut stage, Rect::new(100.0, 100.0, 200.0, 100.0));
    let workspace = stage.group(root, Rect::new(1_000.0, 500.0, 2_000.0, 1_000.0));
    stage.apply();
    let view = rooted_at(&mut stage, window, 200, 100);
    let output = stage.view(2_000, 2_000, 120);
    latch_and_return(&mut stage.scene, view, 1);
    latch_and_return(&mut stage.scene, output, 1);

    stage
        .batch
        .move_node(window, Some(workspace), yuna_scene::ZOrder::Top);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
    let moved = latch(&mut stage.scene, output, 2);
    assert!(
        in_rects(&damage_rects(&moved), 1_150, 650),
        "the output sees it at its new place"
    );
    give_back(&mut stage.scene, moved);
}

#[test]
fn a_new_axis_of_a_views_root_draws_its_children_in_their_new_order() {
    let mut stage = Stage::new();
    let root = stage.root;
    let strip = stage.group(root, Rect::new(500.0, 300.0, 300.0, 100.0));
    // The right one first, so that, unordered, the left one is in front where they overlap.
    let right = stage.fill(strip, Rect::new(100.0, 0.0, 150.0, 100.0));
    let left = stage.fill(strip, Rect::new(0.0, 0.0, 150.0, 100.0));
    stage.batch.set_colour(right, crate::common::colour(1));
    stage.apply();
    let view = rooted_at(&mut stage, strip, 300, 100);
    let unordered = latch(&mut stage.scene, view, 1);
    assert_eq!(
        unordered.entries().last().map(|entry| entry.node),
        Some(left)
    );
    give_back(&mut stage.scene, unordered);

    stage
        .batch
        .set_axis(strip, Some(yuna_scene::Axis::Horizontal));
    stage.apply();
    let ordered = latch(&mut stage.scene, view, 2);
    assert_eq!(
        ordered.entries().last().map(|entry| entry.node),
        Some(right),
        "ordered by place, the right one in front"
    );
    assert!(
        in_rects(&damage_rects(&ordered), 120, 50),
        "where they overlap: {:?}",
        damage_rects(&ordered)
    );
    give_back(&mut stage.scene, ordered);
}

#[test]
fn a_views_target_changed_alone_draws_it_whole() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(10.0, 10.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);

    let mut changed = *stage.scene.view_config(view).expect("the view");
    changed.target = yuna_colour::steps::BlendTarget::new(
        yuna_colour::description::NamedPrimaries::Bt2020.chromaticities(),
        yuna_colour::description::TransferFunction::Gamma22,
        203,
        yuna_colour::steps::BlendFormat::Float16,
        16,
    )
    .expect("an HDR target");
    stage
        .scene
        .configure_view(view, changed)
        .expect("configured");
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(list.damage(1), Damage::Whole);
    assert_eq!(list.target(), changed.target);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_views_transform_changed_alone_draws_it_whole() {
    let mut stage = Stage::new();
    stage.fill(stage.root, Rect::new(10.0, 10.0, 50.0, 50.0));
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);

    let mut changed = *stage.scene.view_config(view).expect("the view");
    // A flip keeps the view's size: only the transform changes.
    changed.transform = yuna_types::Transform::Flipped180;
    stage
        .scene
        .configure_view(view, changed)
        .expect("configured");
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(list.damage(1), Damage::Whole);
    give_back(&mut stage.scene, list);
}

/// A new size draws the next list whole, and no later list's ages reach back past it: none
/// holds the damage of the old size.
#[test]
fn a_view_resized_counts_its_ages_from_its_first_list_at_its_new_size() {
    let mut stage = Stage::new();
    let root = stage.root;
    let lost = stage.fill(root, Rect::new(150.0, 0.0, 20.0, 20.0));
    let kept = stage.fill(root, Rect::new(10.0, 0.0, 20.0, 20.0));
    stage.apply();
    let view = stage.view(200, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    // A change in the part of the view its new size leaves out.
    stage.place(lost, Rect::new(160.0, 0.0, 20.0, 20.0));
    stage.apply();
    latch_and_return(&mut stage.scene, view, 2);

    let mut resized = *stage.scene.view_config(view).expect("the view");
    resized.width = 100;
    stage
        .scene
        .configure_view(view, resized)
        .expect("configured");
    let whole = latch(&mut stage.scene, view, 3);
    assert_eq!(whole.damage(1), Damage::Whole);
    give_back(&mut stage.scene, whole);
    for (frame, x) in [(4, 40.0), (5, 70.0)] {
        stage.place(kept, Rect::new(x, 0.0, 20.0, 20.0));
        stage.apply();
        let list = latch(&mut stage.scene, view, frame);
        let known = (frame - 3) as usize;
        for age in 1..=yuna_scene::BUFFER_AGES {
            match list.damage(age) {
                Damage::Rects(rects) => {
                    assert!(age <= known, "age {age} of list {frame} is known");
                    for rect in rects {
                        assert!(rect.x + rect.width <= 100, "{rect:?} past the new size");
                    }
                }
                Damage::Whole => assert!(age > known, "age {age} of list {frame} is drawn whole"),
            }
        }
        give_back(&mut stage.scene, list);
    }
}

/// A view rooted where no output draws, under a group made inert past the depth bound, draws
/// nothing either: neither the node's content nor what a never-captured group above would blank.
#[test]
fn a_view_rooted_under_an_inert_group_draws_nothing() {
    let mut stage = Stage::new();
    let root = stage.root;
    let private = stage.group(root, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.batch.set_never_captured(private, true);
    let mut deep = private;
    for _ in 0..100 {
        deep = stage.group(deep, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    }
    let moved = stage.group(root, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    let mut chain = moved;
    for _ in 0..39 {
        chain = stage.group(chain, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    }
    let surface = stage.surface(chain, Rect::new(0.0, 0.0, 100.0, 100.0), 1, (100, 100));
    stage.apply();
    // Past the depth bound: `moved` is made inert, what it holds hangs undrawn.
    stage
        .batch
        .move_node(moved, Some(deep), yuna_scene::ZOrder::Top);
    stage.apply();

    let output = stage.view(1_000, 1_000, 120);
    let shown = latch(&mut stage.scene, output, 1);
    assert!(entry_of(&shown, surface).is_none(), "no output draws it");
    give_back(&mut stage.scene, shown);
    for filter in [
        yuna_scene::Filter::OUTPUT,
        yuna_scene::Filter {
            blank_never_captured: true,
            cursors: false,
        },
    ] {
        let mut rooted = ViewConfig {
            root: surface,
            ..config(stage.root, 100, 100, 120)
        };
        rooted.filter = filter;
        let rooted = stage.scene.add_view(rooted).expect("a view");
        let list = latch(&mut stage.scene, rooted, 1);
        assert!(list.entries().is_empty(), "{:?}", list.entries());
        give_back(&mut stage.scene, list);
        stage.scene.remove_view(rooted).expect("removed");
    }
}
