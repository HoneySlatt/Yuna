//! Groups faded or rounded: which the list names, when their entries must be drawn apart, what
//! their entries hide, and what a change of one damages
//! ([ADR-0217](../../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).

use yuna_scene::{
    Batch, Colour, ENTRIES_COMPARED, Filter, JOINED_DEPTH, NodeId, RenderList, ZOrder,
};
use yuna_types::{Point, Rect, Transform};

use crate::common::{
    self, Stage, covered, damage_rects, give_back, latch, latch_and_return, latch_unchanged, pixels,
};

const WINDOW: Rect = Rect {
    x: 10.0,
    y: 10.0,
    w: 60.0,
    h: 40.0,
};
const INSIDE: Rect = Rect {
    x: 10.0,
    y: 10.0,
    w: 20.0,
    h: 10.0,
};

/// A window under the root: a group, an opaque parent that fills it, and a subsurface over a part
/// of that.
struct Window {
    group: NodeId,
    parent: NodeId,
    subsurface: NodeId,
}

fn window(stage: &mut Stage, under: NodeId, place: Rect) -> Window {
    let group = stage.group(under, place);
    let parent = stage.fill(group, Rect::new(0.0, 0.0, place.w, place.h));
    let subsurface = stage.fill(group, INSIDE);
    Window {
        group,
        parent,
        subsurface,
    }
}

/// What `then` reads of the list a view of 100 by 100 gives of the window as `change` leaves it.
fn listed<T>(
    change: impl FnOnce(&mut Batch, &Window),
    then: impl FnOnce(&RenderList, &Window) -> T,
) -> T {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    change(&mut stage.batch, &window);
    stage.apply();
    let view = stage.view(100, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let read = then(&list, &window);
    give_back(&mut stage.scene, list);
    read
}

/// Whether the window's group is to be drawn apart, as `change` leaves it.
fn apart(change: impl FnOnce(&mut Batch, &Window)) -> bool {
    listed(change, |list, window| {
        let [group] = list.groups() else {
            panic!("one group, got {:?}", list.groups());
        };
        assert_eq!(group.node, window.group);
        assert_eq!(group.entries, 0..list.entries().len());
        group.apart
    })
}

fn see_through(batch: &mut Batch, node: NodeId) {
    batch.set_opaque_region(node, &[]);
}

#[test]
fn a_group_that_neither_fades_nor_rounds_what_it_holds_is_not_named() {
    let named = |change: fn(&mut Batch, &Window)| listed(change, |list, _| list.groups().len());
    assert_eq!(named(|_, _| {}), 0);
    // A corner of half a pixel cuts no pixel's centre.
    assert_eq!(named(|batch, w| batch.set_corner_radius(w.group, 0.5)), 0);
    assert_eq!(named(|batch, w| batch.set_corner_radius(w.group, 0.6)), 1);
    assert_eq!(named(|batch, w| batch.set_opacity(w.group, 0.99)), 1);
    assert_eq!(named(|batch, w| batch.set_opacity(w.group, 0.0)), 0);
}

#[test]
fn a_named_group_says_its_opacity_its_box_and_where_it_weighs() {
    let faded = |batch: &mut Batch, w: &Window| {
        batch.set_opacity(w.group, 0.5);
        batch.set_opacity(w.subsurface, 0.5);
        batch.set_clip(w.group, Some(Rect::new(0.0, 0.0, 30.0, 40.0)));
    };
    listed(faded, |list, _| {
        let group = &list.groups()[0];
        let place = group.destination;
        assert_eq!(
            (place.x, place.y, place.width, place.height),
            (10, 10, 60, 40)
        );
        assert_eq!(group.visible, pixels(10, 10, 30, 40));
        assert_eq!(group.weighs().collect::<Vec<_>>(), [group.visible]);
        // An entry's own opacity counts no group's.
        let own: Vec<f32> = list.entries().iter().map(|entry| entry.opacity).collect();
        assert_eq!((group.opacity, own), (0.5, vec![1.0, 0.5]));
        assert_eq!(
            (list.opacity_over_all(0), list.opacity_over_all(1)),
            (0.5, 0.25)
        );
        assert_eq!(list.opacity_over_all(2), 0.0);
        assert!(list.entries().iter().all(|entry| !entry.opaque));
    });
    let rounded = |batch: &mut Batch, w: &Window| batch.set_corner_radius(w.group, 7.5);
    listed(rounded, |list, _| {
        let group = &list.groups()[0];
        let corners = [(10, 10), (62, 10), (10, 42), (62, 42)];
        let corners = corners.map(|(x, y)| pixels(x, y, 8, 8));
        assert_eq!(group.weighs().collect::<Vec<_>>(), corners);
        // The subsurface touches no corner; its parent holds them all.
        let opaque: Vec<bool> = list.entries().iter().map(|entry| entry.opaque).collect();
        assert_eq!(opaque, [false, true]);
    });
}

#[test]
fn a_faded_window_is_drawn_apart_only_where_an_entry_shows_through_another() {
    let fade = |batch: &mut Batch, w: &Window| batch.set_opacity(w.group, 0.5);
    assert!(!apart(fade), "its subsurface hides what it covers");
    assert!(apart(|batch, w| {
        fade(batch, w);
        see_through(batch, w.subsurface);
    }));
    assert!(apart(|batch, w| {
        fade(batch, w);
        batch.set_opacity(w.subsurface, 0.9);
    }));
    assert!(apart(|batch, w| {
        fade(batch, w);
        // A row of it short.
        batch.set_opaque_region(w.subsurface, &[Rect::new(0.0, 0.0, 20.0, 9.0)]);
    }));
    assert!(!apart(|batch, w| {
        fade(batch, w);
        see_through(batch, w.parent);
    }));
    assert!(!apart(|batch, w| {
        fade(batch, w);
        see_through(batch, w.subsurface);
        // Beside its parent, not over it.
        batch.set_size(w.parent, yuna_types::Size { w: 10.0, h: 40.0 });
    }));
}

#[test]
fn a_rounded_window_is_drawn_apart_only_where_its_corners_show_layers() {
    let round = |batch: &mut Batch, w: &Window| {
        batch.set_corner_radius(w.group, 8.0);
        see_through(batch, w.subsurface);
    };
    assert!(!apart(round), "its subsurface touches no corner");
    let in_the_corner = |batch: &mut Batch, w: &Window| {
        round(batch, w);
        batch.set_position(w.subsurface, Point { x: 7.0, y: 7.0 });
    };
    assert!(apart(in_the_corner), "a pixel of the corner's square");
    assert!(!apart(|batch, w| {
        in_the_corner(batch, w);
        batch.set_position(w.subsurface, Point { x: 8.0, y: 7.0 });
    }));
}

#[test]
fn a_rounded_window_hides_what_lies_behind_it_but_at_its_corners() {
    let mut stage = Stage::new();
    let root = stage.root;
    let behind = stage.fill(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let window = window(&mut stage, root, WINDOW);
    stage.batch.set_corner_radius(window.group, 8.0);
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_colour(behind, common::colour(4));
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let damaged = covered(&damage_rects(&list), 100, 100);
    let damaged = |x: usize, y: usize| damaged[y * 100 + x];
    assert!(damaged(5, 5) && damaged(10, 10) && damaged(69, 49));
    assert!(!damaged(18, 10) && !damaged(10, 18) && !damaged(40, 30));
    give_back(&mut stage.scene, list);
}

#[test]
fn groups_within_one_another_are_named_outermost_first() {
    let mut stage = Stage::new();
    let root = stage.root;
    let workspace = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let left = window(&mut stage, workspace, Rect::new(0.0, 0.0, 40.0, 100.0));
    let right = window(&mut stage, workspace, Rect::new(50.0, 0.0, 40.0, 100.0));
    for window in [&left, &right] {
        stage.batch.set_corner_radius(window.group, 6.0);
    }
    stage.batch.set_opacity(workspace, 0.5);
    stage.apply();
    let view = stage.view(100, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let named: Vec<_> = (list.groups().iter())
        .map(|group| (group.node, group.entries.clone(), group.apart))
        .collect();
    // Tiled, each pixel shows one window, and one surface of it: no image.
    let expected = [
        (workspace, 0..4, false),
        (right.group, 2..4, false),
        (left.group, 0..2, false),
    ];
    assert_eq!(named, expected);
    give_back(&mut stage.scene, list);

    // One window over the other: the one in front hides nothing at its corners.
    stage
        .batch
        .set_position(right.group, Point { x: 30.0, y: 10.0 });
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let apart: Vec<bool> = list.groups().iter().map(|group| group.apart).collect();
    assert_eq!(apart, [true, false, false]);
    give_back(&mut stage.scene, list);

    // The workspace rounded where the left window is: a pixel cut twice.
    stage
        .batch
        .set_position(right.group, Point { x: 50.0, y: 0.0 });
    stage.batch.set_opacity(workspace, 1.0);
    stage.batch.set_corner_radius(workspace, 3.0);
    stage.apply();
    let list = latch(&mut stage.scene, view, 3);
    let apart: Vec<bool> = list.groups().iter().map(|group| group.apart).collect();
    assert_eq!(apart, [true, false, false]);
    give_back(&mut stage.scene, list);
}

/// Past the bound, a group's opacity goes to each of its entries, and its corners stay square.
#[test]
fn a_group_too_deep_among_others_fades_its_entries_one_by_one() {
    let mut stage = Stage::new();
    let mut holder = stage.root;
    let place = Rect::new(0.0, 0.0, 50.0, 50.0);
    for _ in 0..=JOINED_DEPTH {
        holder = stage.group(holder, place);
        stage.batch.set_opacity(holder, 0.5);
    }
    stage.batch.set_corner_radius(holder, 9.0);
    stage.fill(holder, place);
    stage.apply();
    let view = stage.view(50, 50, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(list.groups().len(), JOINED_DEPTH);
    assert_eq!(list.entries()[0].opacity, 0.5);
    assert_eq!(list.entries()[0].corner_radius, 0.0);
    assert_eq!(list.opacity_over_all(0), 0.0625);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_group_of_more_entries_than_are_compared_is_drawn_apart() {
    for (count, apart) in [(ENTRIES_COMPARED, false), (ENTRIES_COMPARED + 1, true)] {
        let mut stage = Stage::new();
        let root = stage.root;
        let group = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
        stage.batch.set_opacity(group, 0.5);
        for at in 0..count {
            stage.fill(group, Rect::new(at as f64 * 5.0, 0.0, 5.0, 5.0));
        }
        stage.apply();
        let view = stage.view(100, 100, 120);
        let list = latch(&mut stage.scene, view, 1);
        assert_eq!(
            list.groups()[0].apart,
            apart,
            "{count} entries side by side"
        );
        give_back(&mut stage.scene, list);
    }
}

/// The damage of the window's list after `change`, the window as `before` left it; none when nothing
/// changed.
fn damage_of(
    before: impl FnOnce(&mut Batch, &Window),
    change: impl FnOnce(&mut Batch, &Window),
) -> Option<Vec<yuna_types::PixelRect>> {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    before(&mut stage.batch, &window);
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    change(&mut stage.batch, &window);
    stage.apply();
    match stage
        .scene
        .latch(view, yuna_types::FrameId(2), &mut stage.effects)
    {
        Ok(yuna_scene::Latch::List(list)) => {
            let rects = damage_rects(&list);
            give_back(&mut stage.scene, list);
            Some(rects)
        }
        Ok(yuna_scene::Latch::Unchanged) => None,
        other => panic!("expected a list, got {other:?}"),
    }
}

#[test]
fn a_change_of_a_group_damages_what_it_holds_and_nothing_else_does() {
    let all = Some(vec![pixels(10, 10, 60, 40)]);
    let nothing = |_: &mut Batch, _: &Window| {};
    let fade = |batch: &mut Batch, w: &Window| batch.set_opacity(w.group, 0.5);
    let round = |batch: &mut Batch, w: &Window| batch.set_corner_radius(w.group, 8.0);
    assert_eq!(damage_of(nothing, fade), all, "it starts to fade");
    assert_eq!(damage_of(fade, |b, w| b.set_opacity(w.group, 0.4)), all);
    assert_eq!(damage_of(fade, |b, w| b.set_opacity(w.group, 1.0)), all);
    assert_eq!(
        damage_of(round, |b, w| b.set_corner_radius(w.group, 9.0)),
        all
    );
    assert_eq!(
        damage_of(round, |b, w| b.set_corner_radius(w.group, 0.0)),
        all
    );
    // Its box alone grows, its corners with it.
    let grow = |batch: &mut Batch, w: &Window| {
        batch.set_size(w.group, yuna_types::Size { w: 70.0, h: 40.0 });
    };
    assert_eq!(damage_of(round, grow), all);
    assert_eq!(damage_of(fade, |b, w| b.set_opacity(w.group, 0.5)), None);
    // An entry's change stays its own.
    let recolour = |batch: &mut Batch, w: &Window| {
        batch.set_colour(w.subsurface, Colour::default());
    };
    assert_eq!(
        damage_of(fade, recolour),
        Some(vec![pixels(20, 20, 20, 10)])
    );
}

/// A surface its client says is opaque is drawn so where nothing weighs on it: its texels' alpha
/// counts no more.
#[test]
fn an_entry_said_opaque_in_a_faded_group_is_damaged() {
    let mut stage = Stage::new();
    let root = stage.root;
    let group = stage.group(root, WINDOW);
    let within = Rect::new(0.0, 0.0, WINDOW.w, WINDOW.h);
    // Alone in its group, which is drawn straight before and after: nothing else damages it.
    let surface = stage.surface(group, within, 7, (60, 40));
    stage.batch.set_opacity(group, 0.5);
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_opaque_region(surface, &[within]);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(damage_rects(&list), [pixels(10, 10, 60, 40)]);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_workspaces_fade_damages_the_rounded_windows_it_holds() {
    let mut stage = Stage::new();
    let root = stage.root;
    let workspace = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let window = window(&mut stage, workspace, WINDOW);
    stage.batch.set_corner_radius(window.group, 8.0);
    stage.batch.set_opacity(workspace, 0.5);
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_opacity(workspace, 0.6);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(damage_rects(&list), [pixels(10, 10, 60, 40)]);
    give_back(&mut stage.scene, list);
}

/// A window with a rounded part, shown by itself and by a preview: each time it is a group of its
/// own, which nothing that changes elsewhere damages.
#[test]
fn a_rounded_group_shown_twice_is_not_damaged_by_what_changes_elsewhere() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    let part = stage.group(window.group, INSIDE);
    stage.fill(part, Rect::new(0.0, 0.0, 20.0, 10.0));
    stage.batch.set_corner_radius(part, 5.0);
    let preview = stage.id();
    let top = ZOrder::Top;
    stage
        .batch
        .create_preview(preview, Some(root), top, window.group);
    stage.place(preview, Rect::new(100.0, 10.0, 60.0, 40.0));
    let other = stage.fill(root, Rect::new(180.0, 80.0, 4.0, 4.0));
    stage.apply();
    let view = stage.view(200, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(list.groups().len(), 2);
    give_back(&mut stage.scene, list);
    stage.batch.set_position(other, Point { x: 184.0, y: 80.0 });
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let damaged = damage_rects(&list);
    assert!(damaged.iter().all(|rect| rect.x >= 180), "{damaged:?}");
    give_back(&mut stage.scene, list);
}

/// A group drawn otherwise than in the last list, flat or apart, is drawn again where it weighs: its
/// pixels round otherwise.
#[test]
fn a_group_drawn_apart_or_no_longer_is_damaged_where_it_weighs() {
    let fade = |batch: &mut Batch, w: &Window| batch.set_opacity(w.group, 0.5);
    let see_through = |batch: &mut Batch, w: &Window| see_through(batch, w.subsurface);
    let all = Some(vec![pixels(10, 10, 60, 40)]);
    assert_eq!(damage_of(fade, see_through), all);
    let back = |batch: &mut Batch, w: &Window| {
        batch.set_opaque_region(w.subsurface, &[Rect::new(0.0, 0.0, 20.0, 10.0)])
    };
    let through = |batch: &mut Batch, w: &Window| {
        fade(batch, w);
        see_through(batch, w);
    };
    assert_eq!(damage_of(through, back), all);
    // Its image starts elsewhere: its parent no longer reaches its left edge.
    let shift =
        |batch: &mut Batch, w: &Window| batch.set_position(w.parent, Point { x: 5.0, y: 0.0 });
    assert_eq!(damage_of(through, shift), all);
}

#[test]
fn a_group_whose_fade_ends_or_that_goes_leaves_nothing_named() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    stage.batch.set_opacity(window.group, 0.5);
    stage.apply();
    let view = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, view, 1);
    // Its entries put elsewhere, faded no more, at the same place.
    let bare = stage.group(root, WINDOW);
    for node in [window.parent, window.subsurface] {
        stage.batch.move_node(node, Some(bare), ZOrder::Top);
    }
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(damage_rects(&list), [pixels(10, 10, 60, 40)]);
    assert!(list.groups().is_empty());
    give_back(&mut stage.scene, list);
    stage.batch.destroy(window.group);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_snapshot_and_a_preview_are_rounded_and_faded_as_their_window() {
    let mut stage = Stage::new();
    stage.scene.set_snapshot_budget(u64::MAX);
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    see_through(&mut stage.batch, window.subsurface);
    stage.batch.set_corner_radius(window.group, 4.0);
    stage.batch.set_opacity(window.group, 0.5);
    // Twice as wide and as high.
    let place = Rect::new(100.0, 0.0, 120.0, 80.0);
    let (snapshot, preview) = (stage.id(), stage.id());
    let top = ZOrder::Top;
    stage
        .batch
        .create_snapshot(snapshot, Some(root), top, window.group);
    stage
        .batch
        .create_preview(preview, Some(root), top, window.group);
    for node in [snapshot, preview] {
        stage.place(node, place);
        stage.batch.set_opacity(node, 0.5);
    }
    stage.apply();
    let view = stage.view(300, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let named: Vec<_> = (list.groups().iter())
        .map(|group| (group.node, group.opacity, group.corner_radius, group.apart))
        .collect();
    let expected = [
        (preview, 0.25, 8.0, true),
        (snapshot, 0.25, 8.0, true),
        (window.group, 0.5, 4.0, true),
    ];
    assert_eq!(named, expected);
    give_back(&mut stage.scene, list);
}

/// Turned by the view, a window's corners turn with it.
#[test]
fn a_rounded_window_weighs_at_its_corners_in_a_turned_view() {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = window(&mut stage, root, WINDOW);
    stage.batch.set_corner_radius(window.group, 5.0);
    stage.apply();
    let mut config = common::config(root, 200, 100, 120);
    config.transform = Transform::Rotate90;
    let view = stage.scene.add_view(config).expect("a view");
    let list = latch(&mut stage.scene, view, 1);
    let group = &list.groups()[0];
    let place = group.destination;
    assert_eq!((place.width, place.height), (40, 60));
    let zones: Vec<_> = group.weighs().collect();
    assert_eq!(zones.len(), 4);
    assert_eq!(
        (i64::from(zones[0].x), i64::from(zones[0].y)),
        (i64::from(place.x), i64::from(place.y))
    );
    give_back(&mut stage.scene, list);
}

/// In a capture, a window never captured shows a blank: at opacity 1 when it is the one that fades,
/// and fading with the workspace that holds it.
#[test]
fn a_blank_is_whole_for_its_own_window_and_fades_with_a_workspace_around_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    let workspace = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let window = window(&mut stage, workspace, WINDOW);
    stage.batch.set_never_captured(window.group, true);
    stage.batch.set_opacity(window.group, 0.5);
    stage.batch.set_corner_radius(window.group, 9.0);
    stage.apply();
    let mut config = common::config(root, 100, 100, 120);
    config.filter = Filter {
        blank_never_captured: true,
        cursors: true,
    };
    let capture = stage.scene.add_view(config).expect("a capture");
    let list = latch(&mut stage.scene, capture, 1);
    assert!(list.groups().is_empty() && list.entries()[0].opaque);
    assert_eq!(list.opacity_over_all(0), 1.0);
    give_back(&mut stage.scene, list);
    stage.batch.set_opacity(workspace, 0.5);
    stage.apply();
    let list = latch(&mut stage.scene, capture, 2);
    let [blank] = list.entries() else {
        panic!("one blank, got {:?}", list.entries());
    };
    assert_eq!((blank.node, blank.opaque), (window.group, false));
    assert_eq!(list.opacity_over_all(0), 0.5);
    give_back(&mut stage.scene, list);
}
