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
