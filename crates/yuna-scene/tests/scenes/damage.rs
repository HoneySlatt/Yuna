//! Damage (ADR-0133, ADR-0188): per entry and per view; a surface's own damage mapped from buffer
//! pixels through its source, size and transform, and the view's; a node moved damaging its old
//! and new place, one destroyed its old place; what opaque nodes in front hide taken away, but not
//! by translucent ones, groups below opacity 1, or rounded corners; each age's damage the union
//! of the last changes; a node's damage never reaching another view; a node wider than 64 bits of
//! pixels hiding and damaging where the renderer draws it.

use yuna_scene::{Damage, NodeId};
use yuna_types::{BufferRect, BufferSourceRect, PixelRect, Point, Rect, Transform};

use crate::common::{
    self, Stage, colour, covered, damage_rects, entry_of, give_back, latch, latch_and_return,
    latch_unchanged, pixels,
};

#[test]
fn a_change_damages_its_own_entry_and_the_view_only_there() {
    let mut stage = Stage::new();
    let root = stage.root;
    let a = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    let b = stage.fill(root, Rect::new(20.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(50, 20, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_colour(a, colour(4));
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    assert_eq!(
        entry_of(&list, a).and_then(|e| e.damage),
        Some(pixels(0, 0, 10, 10))
    );
    assert_eq!(entry_of(&list, b).and_then(|e| e.damage), None);
    assert_eq!(damage_rects(&list), [pixels(0, 0, 10, 10)]);
    give_back(&mut stage.scene, list);
}

/// A surface showing a buffer of `size`, `transform` and `source`, at `place`, committed again
/// with `damage`; the damage its entry gives in a view of 100 by 100 at scale 1, turned by
/// `view_transform`. `None` when the view found nothing changed.
fn surface_damage(
    place: Rect,
    size: (u32, u32),
    transform: Transform,
    source: Option<BufferSourceRect>,
    view_transform: Transform,
    damage: BufferRect,
) -> Option<PixelRect> {
    let mut stage = Stage::new();
    let root = stage.root;
    let surface = stage.surface(root, place, 1, size);
    stage.batch.set_buffer_transform(surface, transform);
    stage.batch.set_source(surface, source);
    stage.apply();
    let mut config = common::config(root, 100, 100, 120);
    config.transform = view_transform;
    let view = stage.scene.add_view(config).expect("a view");
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.damage_surface(surface, 2, &[damage]);
    stage.apply();
    let mut effects = yuna_scene::Effects::new();
    match stage
        .scene
        .latch(view, yuna_types::FrameId(2), &mut effects)
    {
        Ok(yuna_scene::Latch::List(list)) => {
            let entry = entry_of(&list, surface).expect("drawn").damage;
            assert_eq!(entry.map(|rect| vec![rect]), Some(damage_rects(&list)));
            give_back(&mut stage.scene, list);
            entry
        }
        Ok(yuna_scene::Latch::Unchanged) => None,
        other => panic!("{other:?}"),
    }
}

fn buffer_rect(x: u32, y: u32, width: u32, height: u32) -> BufferRect {
    BufferRect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn a_surfaces_damage_maps_from_buffer_pixels_through_source_size_and_transform() {
    // A buffer of twice the surface's size: half a pixel per buffer pixel, a pixel wider each way
    // for a renderer that filters linearly.
    assert_eq!(
        surface_damage(
            Rect::new(10.0, 20.0, 50.0, 40.0),
            (100, 80),
            Transform::Normal,
            None,
            Transform::Normal,
            buffer_rect(10, 10, 20, 20)
        ),
        Some(pixels(14, 24, 12, 12))
    );
    // A buffer turned a quarter: pixel for pixel, its top-left corner shows at the bottom-left.
    assert_eq!(
        surface_damage(
            Rect::new(0.0, 0.0, 20.0, 40.0),
            (40, 20),
            Transform::Rotate90,
            None,
            Transform::Normal,
            buffer_rect(0, 0, 10, 5)
        ),
        Some(pixels(0, 30, 5, 10))
    );
    // A source that shows the buffer's right half: a change there shows, one outside does not.
    let right_half = Some(BufferSourceRect {
        x: 20.0,
        y: 0.0,
        w: 20.0,
        h: 20.0,
    });
    assert_eq!(
        surface_damage(
            Rect::new(0.0, 0.0, 20.0, 20.0),
            (40, 20),
            Transform::Normal,
            right_half,
            Transform::Normal,
            buffer_rect(25, 5, 2, 2)
        ),
        Some(pixels(5, 5, 2, 2))
    );
    assert_eq!(
        surface_damage(
            Rect::new(0.0, 0.0, 20.0, 20.0),
            (40, 20),
            Transform::Normal,
            right_half,
            Transform::Normal,
            buffer_rect(0, 0, 5, 5)
        ),
        None
    );
    // The view's own transform: turned a half, the top-left corner shows at the bottom-right.
    assert_eq!(
        surface_damage(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            (10, 10),
            Transform::Normal,
            None,
            Transform::Rotate180,
            buffer_rect(0, 0, 2, 2)
        ),
        Some(pixels(98, 98, 2, 2))
    );
}

#[test]
fn a_moved_node_damages_its_old_and_new_place_and_a_destroyed_one_its_old() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(100, 20, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_position(fill, Point { x: 50.0, y: 0.0 });
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let damaged = covered(&damage_rects(&list), 100, 20);
    assert!(damaged[5] && damaged[55], "both places");
    assert!(!damaged[30], "not what lies between");
    give_back(&mut stage.scene, list);
    stage.batch.destroy(fill);
    stage.apply();
    let list = latch(&mut stage.scene, view, 3);
    assert_eq!(damage_rects(&list), [pixels(50, 0, 10, 10)]);
    assert!(list.entries().is_empty());
    give_back(&mut stage.scene, list);
}

/// A fill behind and an opaque fill in front of part of it; `front` changes the one in front, or
/// the group it is put in, before the one behind changes colour. Gives the pixels drawn again.
fn behind_a_front(front: impl FnOnce(&mut Stage, NodeId, NodeId)) -> impl Fn(u32, u32) -> bool {
    let mut stage = Stage::new();
    let root = stage.root;
    let behind = stage.fill(root, Rect::new(0.0, 0.0, 40.0, 40.0));
    let holder = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let ahead = stage.fill(holder, Rect::new(10.0, 10.0, 20.0, 20.0));
    front(&mut stage, holder, ahead);
    stage.apply();
    let view = stage.view(50, 50, 120);
    latch_and_return(&mut stage.scene, view, 1);
    stage.batch.set_colour(behind, colour(2));
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    let damaged = covered(&damage_rects(&list), 50, 50);
    give_back(&mut stage.scene, list);
    move |x, y| damaged[(y * 50 + x) as usize]
}

#[test]
fn opaque_nodes_in_front_hide_damage_and_translucent_ones_do_not() {
    let plain = behind_a_front(|_, _, _| {});
    assert!(plain(5, 5) && !plain(15, 15) && !plain(29, 29));
    let translucent = behind_a_front(|stage, _, ahead| stage.batch.set_opacity(ahead, 0.5));
    assert!(translucent(15, 15));
    let group_below_one = behind_a_front(|stage, holder, _| stage.batch.set_opacity(holder, 0.9));
    assert!(
        group_below_one(15, 15),
        "a group below opacity 1 hides nothing"
    );
    let rounded = behind_a_front(|stage, _, ahead| stage.batch.set_corner_radius(ahead, 4.0));
    assert!(
        rounded(10, 10) && rounded(29, 29),
        "its rounded corners hide nothing"
    );
    assert!(!rounded(15, 15) && !rounded(12, 20) && !rounded(20, 12));
}

#[test]
fn the_damage_of_each_age_is_the_union_of_the_last_changes() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fills: Vec<NodeId> = (0..20u32)
        .map(|index| stage.fill(root, Rect::new(f64::from(index) * 5.0, 0.0, 2.0, 2.0)))
        .collect();
    stage.apply();
    let view = stage.view(100, 4, 120);
    latch_and_return(&mut stage.scene, view, 0);
    // Frame n changes fill n alone.
    let mut last = None;
    for (frame, fill) in fills.iter().enumerate() {
        stage.batch.set_colour(*fill, colour(frame as u32 + 1));
        stage.apply();
        if let Some(list) = last.take() {
            give_back(&mut stage.scene, list);
        }
        last = Some(latch(&mut stage.scene, view, frame as u64 + 1));
    }
    let list = last.expect("a list");
    for age in 1..=yuna_scene::BUFFER_AGES {
        let Damage::Rects(rects) = list.damage(age) else {
            panic!("age {age} is known");
        };
        let damaged = covered(rects, 100, 4);
        for (index, _) in fills.iter().enumerate() {
            let changed_within = index + age >= fills.len();
            assert_eq!(
                damaged[index * 5],
                changed_within,
                "age {age}, fill {index}"
            );
        }
    }
    assert_eq!(list.damage(yuna_scene::BUFFER_AGES + 1), Damage::Whole);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_nodes_damage_does_not_leak_into_another_view() {
    let mut stage = Stage::new();
    let root = stage.root;
    let left = stage.fill(root, Rect::new(10.0, 10.0, 10.0, 10.0));
    let right = stage.fill(root, Rect::new(1_010.0, 10.0, 10.0, 10.0));
    let across = stage.fill(root, Rect::new(90.0, 50.0, 1_000.0, 10.0));
    stage.apply();
    let first = stage.view(100, 100, 120);
    let mut config = common::config(root, 100, 100, 120);
    config.origin = Point { x: 1_000.0, y: 0.0 };
    let second = stage.scene.add_view(config).expect("a view");
    for view in [first, second] {
        latch_and_return(&mut stage.scene, view, 1);
    }
    stage.batch.set_colour(left, colour(3));
    stage.apply();
    let list = latch(&mut stage.scene, first, 2);
    assert_eq!(damage_rects(&list), [pixels(10, 10, 10, 10)]);
    give_back(&mut stage.scene, list);
    latch_unchanged(&mut stage.scene, second);
    // A node both views show: each damages its own part.
    stage.batch.set_colour(across, colour(4));
    stage.apply();
    let list = latch(&mut stage.scene, first, 3);
    assert_eq!(damage_rects(&list), [pixels(90, 50, 10, 10)]);
    give_back(&mut stage.scene, list);
    let list = latch(&mut stage.scene, second, 3);
    assert_eq!(damage_rects(&list), [pixels(0, 50, 90, 10)]);
    assert!(entry_of(&list, right).is_some_and(|entry| entry.damage.is_none()));
    give_back(&mut stage.scene, list);
}

/// A node `1e19` units wide from `-5e18`: its edges in device pixels fit 64 bits, their distance
/// does not. The list cuts its destination to what 32 bits hold; what the node hides and where its
/// changes show are worked out on that cut destination, where the renderer draws it.
fn far_wider_than_the_view() -> Rect {
    Rect::new(-5.0e18, 0.0, 1.0e19, 10.0)
}

#[test]
fn a_fill_wider_than_64_bits_of_pixels_hides_what_lies_behind_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    let behind = stage.fill(root, Rect::new(0.0, 0.0, 5.0, 5.0));
    let place = far_wider_than_the_view();
    let wide = stage.fill(root, place);
    stage.apply();
    let view = stage.view(64, 64, 120);
    let list = latch(&mut stage.scene, view, 1);
    let entry = entry_of(&list, wide).expect("drawn");
    assert!(entry.opaque);
    assert_eq!(entry.visible, pixels(0, 0, 64, 10));
    assert_eq!(
        entry.destination,
        yuna_types::DeviceRect {
            x: -(1 << 30),
            y: 0,
            width: 1 << 31,
            height: 10
        }
    );
    give_back(&mut stage.scene, list);
    // What changes behind it is hidden: nothing to draw again.
    stage.batch.set_colour(behind, colour(5));
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_change_of_a_surface_wider_than_64_bits_of_pixels_shows_where_it_is_drawn() {
    let mut stage = Stage::new();
    let root = stage.root;
    // An 8 by 8 buffer stretched over the cut destination, 2^31 pixels from -2^30: its fifth
    // column covers the view's first pixels.
    let surface = stage.surface(root, far_wider_than_the_view(), 1, (8, 8));
    stage.apply();
    let view = stage.view(64, 64, 120);
    latch_and_return(&mut stage.scene, view, 1);
    let change = |x| BufferRect {
        x,
        y: 0,
        width: 1,
        height: 1,
    };
    stage.batch.damage_surface(surface, 2, &[change(4)]);
    stage.apply();
    let list = latch(&mut stage.scene, view, 2);
    // Its first row is 1.25 pixels tall: rounded out to 2, a pixel more each way for filtering,
    // cut to the view.
    assert_eq!(
        entry_of(&list, surface).and_then(|entry| entry.damage),
        Some(pixels(0, 0, 64, 3))
    );
    give_back(&mut stage.scene, list);
    // Its first column lies a billion pixels left of the view.
    stage.batch.damage_surface(surface, 3, &[change(0)]);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}
