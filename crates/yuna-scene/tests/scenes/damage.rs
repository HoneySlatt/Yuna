//! Damage (ADR-0133, ADR-0188): per entry and per view; a surface's own damage mapped from buffer
//! pixels through its source, size and transform, and the view's; a node moved damaging its old
//! and new place, one destroyed its old place; what opaque nodes in front hide taken away, but not
//! by translucent ones, groups below opacity 1, or rounded corners; each age's damage the union
//! of the last changes; a node's damage never reaching another view; a node wider than 64 bits of
//! pixels hiding and damaging where the renderer draws it.

use std::collections::HashMap;

use yuna_scene::{Damage, NodeId, ViewConfig};
use yuna_types::{BufferRect, BufferSourceRect, PixelRect, Point, Rect, Transform};

use crate::common::{
    self, Stage, colour, config, covered, damage_rects, entry_of, give_back, latch,
    latch_and_return, latch_unchanged, pixels,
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
    // An 8 by 8 buffer stretched over 10^19 pixels, half of them left of the view: its fifth column
    // covers the view, and far more than the 2^30 pixels the destination is cut to.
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

/// A surface wider than the device limit shows, on the part of it kept, what it shows there whole:
/// its source is cut with its destination, through each transform of its buffer.
#[test]
fn a_surface_cut_at_the_device_limit_is_not_squeezed() {
    let mut stage = Stage::new();
    let root = stage.root;
    // Twice the limit wide, from the view's corner: half of it is kept.
    let place = Rect::new(0.0, 0.0, f64::from(1_u32 << 31), 8.0);
    let surface = stage.surface(root, place, 1, (8, 8));
    stage.apply();
    let view = stage.view(64, 64, 120);
    let source = |x, y, w, h| yuna_types::BufferSourceRect { x, y, w, h };
    // The surface's left half, in the buffer: a quarter turn puts the buffer's top row up the
    // surface's left side.
    for (frame, (transform, kept)) in [
        (Transform::Normal, source(0.0, 0.0, 4.0, 8.0)),
        (Transform::Rotate90, source(0.0, 0.0, 8.0, 4.0)),
        (Transform::Rotate180, source(4.0, 0.0, 4.0, 8.0)),
        (Transform::Rotate270, source(0.0, 4.0, 8.0, 4.0)),
        (Transform::Flipped, source(4.0, 0.0, 4.0, 8.0)),
        (Transform::Flipped90, source(0.0, 0.0, 8.0, 4.0)),
        (Transform::Flipped180, source(0.0, 0.0, 4.0, 8.0)),
        (Transform::Flipped270, source(0.0, 4.0, 8.0, 4.0)),
    ]
    .into_iter()
    .enumerate()
    {
        stage.batch.set_buffer_transform(surface, transform);
        // So that the first, with no turn, gives a list too.
        stage.batch.set_opacity(surface, 1.0 - frame as f32 / 100.0);
        stage.apply();
        let list = latch(&mut stage.scene, view, 1 + frame as u64);
        let entry = entry_of(&list, surface).expect("drawn");
        assert_eq!(entry.destination.width, 1 << 30);
        let yuna_scene::Content::Buffer { source, .. } = entry.content else {
            panic!("a buffer's entry");
        };
        assert_eq!(source, kept, "{transform:?}");
        give_back(&mut stage.scene, list);
    }
}

/// A surface wider than the device limit hides what lies behind its opaque region alone, and not
/// where that region would lie on the part of it kept, seen as it is and through a view turned half
/// round.
#[test]
fn a_surface_cut_at_the_device_limit_keeps_its_opaque_region_in_place() {
    for transform in [Transform::Normal, Transform::Rotate180] {
        // Four times the limit wide, half of it left of the view.
        let limit = f64::from(1 << 30);
        for (opaque, hides) in [
            // From the view's left edge on, then from a limit right of it on.
            (Rect::new(2.0 * limit, 0.0, limit, 8.0), true),
            (Rect::new(3.0 * limit, 0.0, limit, 8.0), false),
        ] {
            let mut stage = Stage::new();
            let root = stage.root;
            let place = Rect::new(-2.0 * limit, 0.0, 4.0 * limit, 8.0);
            let surface = stage.surface(root, place, 1, (8, 8));
            stage.batch.set_opaque_region(surface, &[opaque]);
            stage.apply();
            let turned = ViewConfig {
                transform,
                ..config(root, 64, 64, 120)
            };
            let view = stage.scene.add_view(turned).expect("a view");
            let list = latch(&mut stage.scene, view, 1);
            let entry = entry_of(&list, surface).expect("drawn");
            assert_eq!(entry.opaque, hides, "{transform:?}, {opaque:?}");
            assert_eq!(entry.destination.width, 1 << 31);
            give_back(&mut stage.scene, list);
        }
    }
}

/// A surface opaque in part is drawn over nothing in its opaque pieces and blended elsewhere: a
/// client that changes that region alone changes what shows where a filter mixes the two. The
/// region said again as it was changes nothing.
#[test]
fn a_change_of_the_opaque_region_alone_damages_its_entry() {
    let mut stage = Stage::new();
    let root = stage.root;
    let surface = stage.surface(root, Rect::new(4.0, 4.0, 20.0, 20.0), 1, (31, 31));
    let left = Rect::new(0.0, 0.0, 10.0, 20.0);
    stage.batch.set_opaque_region(surface, &[left]);
    stage.apply();
    let view = stage.view(50, 50, 120);
    latch_and_return(&mut stage.scene, view, 1);
    for (frame, region) in [
        // As many rectangles, none, then one again.
        vec![Rect::new(5.0, 0.0, 10.0, 20.0)],
        vec![],
        vec![left],
    ]
    .into_iter()
    .enumerate()
    {
        stage.batch.set_opaque_region(surface, &region);
        stage.apply();
        let list = latch(&mut stage.scene, view, 2 + frame as u64);
        assert_eq!(damage_rects(&list), [pixels(4, 4, 20, 20)], "{region:?}");
        give_back(&mut stage.scene, list);
    }
    stage.batch.set_opaque_region(surface, &[left]);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);

    // The node grows by less than a pixel: the same region covers less of it.
    stage
        .batch
        .set_size(surface, yuna_types::Size { w: 20.4, h: 20.0 });
    stage.apply();
    let list = latch(&mut stage.scene, view, 5);
    assert_eq!(damage_rects(&list), [pixels(4, 4, 20, 20)]);
    give_back(&mut stage.scene, list);

    // Seen through, it hides nothing, whatever its region.
    stage.batch.set_opacity(surface, 0.5);
    stage.apply();
    latch_and_return(&mut stage.scene, view, 6);
    stage.batch.set_opaque_region(surface, &[]);
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

/// A view numbers the lists it gives, and no other: what tells a renderer how old an image is.
#[test]
fn a_view_numbers_the_lists_it_gives() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let (view, other) = (stage.view(50, 50, 120), stage.view(50, 50, 120));
    let mut numbers = Vec::new();
    for frame in 1..4 {
        let place = Point {
            x: frame as f64,
            y: 0.0,
        };
        stage.batch.set_position(fill, place);
        stage.apply();
        let list = latch(&mut stage.scene, view, frame);
        numbers.push(list.number());
        give_back(&mut stage.scene, list);
        // Nothing changed: no list, and no number.
        latch_unchanged(&mut stage.scene, view);
    }
    // A change of its configuration draws it whole, and does not start again.
    stage
        .scene
        .configure_view(view, config(root, 60, 50, 120))
        .expect("a configuration");
    let list = latch(&mut stage.scene, view, 5);
    numbers.push(list.number());
    give_back(&mut stage.scene, list);
    assert_eq!(numbers, [1, 2, 3, 4]);
    let list = latch(&mut stage.scene, other, 6);
    assert_eq!(list.number(), 1);
    give_back(&mut stage.scene, list);
}

/// The list tells where each entry hides what lies behind it, in the view's pixels as they are
/// turned: its opaque region rounded inward, less its rounded corners' squares.
#[test]
fn a_list_tells_each_entrys_opaque_pieces() {
    let mut stage = Stage::new();
    let root = stage.root;
    let back = stage.fill(root, Rect::new(0.0, 0.0, 30.0, 20.0));
    stage.batch.set_corner_radius(back, 2.0);
    let none = stage.surface(root, Rect::new(2.0, 2.0, 8.0, 8.0), 1, (8, 8));
    let part = stage.surface(root, Rect::new(4.0, 6.0, 10.0, 10.0), 2, (10, 10));
    stage
        .batch
        .set_opaque_region(part, &[Rect::new(1.3, 1.0, 5.4, 4.0)]);
    let seen_through = stage.fill(root, Rect::new(0.0, 0.0, 5.0, 5.0));
    stage.batch.set_opacity(seen_through, 0.5);
    stage.apply();
    for (transform, corners, content) in [
        (
            Transform::Normal,
            [pixels(0, 2, 30, 16), pixels(2, 0, 26, 20)],
            pixels(6, 7, 4, 4),
        ),
        (
            Transform::Rotate180,
            [pixels(10, 22, 30, 16), pixels(12, 20, 26, 20)],
            pixels(30, 29, 4, 4),
        ),
    ] {
        let turned = ViewConfig {
            transform,
            ..config(root, 40, 40, 120)
        };
        let view = stage.scene.add_view(turned).expect("a view");
        let list = latch(&mut stage.scene, view, 1);
        let pieces = |node: NodeId| -> Vec<PixelRect> {
            let entries = list.entries();
            let index = entries.iter().position(|entry| entry.node == node);
            list.opaque_pieces(index.expect("drawn")).collect()
        };
        assert_eq!(pieces(back), corners, "{transform:?}");
        assert_eq!(pieces(none), [], "{transform:?}");
        assert_eq!(pieces(part), [content], "{transform:?}");
        assert_eq!(pieces(seen_through), [], "{transform:?}");
        assert_eq!(list.opaque_pieces(4).count(), 0, "past the last entry");
        give_back(&mut stage.scene, list);
    }
}

/// An entry's point of the view is a point of its buffer, through its destination, its transform
/// and its source.
#[test]
fn an_entry_maps_its_pixels_to_its_buffer() {
    let mut stage = Stage::new();
    let root = stage.root;
    let surface = stage.surface(root, Rect::new(10.0, 20.0, 40.0, 20.0), 1, (30, 50));
    stage
        .batch
        .set_buffer_transform(surface, Transform::Rotate90);
    stage.batch.set_source(
        surface,
        Some(BufferSourceRect {
            x: 5.0,
            y: 10.0,
            w: 20.0,
            h: 40.0,
        }),
    );
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 5.0, 5.0));
    stage.apply();
    let view = stage.view(100, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let entry = entry_of(&list, surface).expect("drawn");
    let corners = [(10.0, 20.0), (50.0, 20.0), (10.0, 40.0), (50.0, 40.0)];
    let mut found: Vec<(f64, f64)> = corners
        .iter()
        .filter_map(|&(x, y)| entry.buffer_point(x, y))
        .collect();
    // Along the view's width the buffer is read down its height.
    let (first, along) = (found[0], found[1]);
    assert_eq!(first.0, along.0);
    assert_eq!((first.1 - along.1).abs(), 40.0);
    found.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    // The source's four corners.
    assert_eq!(
        found,
        [(5.0, 10.0), (5.0, 50.0), (25.0, 10.0), (25.0, 50.0)]
    );
    assert_eq!(entry.buffer_point(30.0, 30.0), Some((15.0, 30.0)));
    let entry = entry_of(&list, fill).expect("drawn");
    assert_eq!(entry.buffer_point(1.0, 1.0), None);
    give_back(&mut stage.scene, list);
}

/// What a plain bilinear filter reads for `entry`, a buffer `width` by `height` texels: for each
/// texel, the pixels of the entry's visible region whose colour it moves. A pixel is sampled at
/// its centre, through the destination, the transform and the source; it reads the two texels on
/// each axis whose centres lie around that point, weighted by how near each is, the buffer's edge
/// texels standing for those past it. A texel of weight under a billionth moves nothing.
fn bilinear_reads(
    entry: &yuna_scene::Entry,
    width: u32,
    height: u32,
) -> HashMap<(u32, u32), Vec<(u32, u32)>> {
    let yuna_scene::Content::Buffer { source, .. } = entry.content else {
        panic!("a buffer's entry");
    };
    let destination = entry.destination;
    let (dx, dy) = (f64::from(destination.x), f64::from(destination.y));
    let (dw, dh) = (f64::from(destination.width), f64::from(destination.height));
    let back = common::undo(entry.transform);
    // The texels read along one axis, at texel coordinate `at`, with their weights.
    let along = |at: f64, count: u32| {
        let centre = at - 0.5;
        let low = centre.floor();
        let weight = centre - low;
        let clamp = |texel: f64| texel.clamp(0.0, f64::from(count - 1)) as u32;
        [(clamp(low), 1.0 - weight), (clamp(low + 1.0), weight)]
    };
    let visible = entry.visible;
    let mut reads: HashMap<(u32, u32), Vec<(u32, u32)>> = HashMap::new();
    for y in visible.y..visible.y + visible.height {
        for x in visible.x..visible.x + visible.width {
            let p = (f64::from(x) + 0.5 - dx) / dw;
            let q = (f64::from(y) + 0.5 - dy) / dh;
            let (a, b) = common::turn(back, p, q);
            let u = source.x + a * source.w;
            let v = source.y + b * source.h;
            let mut read = Vec::with_capacity(4);
            for (tx, wx) in along(u, width) {
                for (ty, wy) in along(v, height) {
                    if wx * wy > 1e-9 && !read.contains(&(tx, ty)) {
                        read.push((tx, ty));
                    }
                }
            }
            for texel in read {
                reads.entry(texel).or_default().push((x, y));
            }
        }
    }
    reads
}

/// One surface the bilinear test shows: its place, its buffer's size, its source, its transform.
struct Shown {
    place: Rect,
    buffer: (u32, u32),
    source: Option<BufferSourceRect>,
    transform: Transform,
}

/// A change of one texel at any place of a buffer, shown at any scale from a half to eight times
/// its size, through a viewport's source or none, turned or not: every pixel whose colour a plain
/// bilinear filter moves lies inside the entry's damage, and the view's. A linear filter enlarging
/// k times spreads a texel about (k + 1) / 2 pixels each way: past a pixel from k = 3 on.
#[test]
fn a_changed_texel_stays_inside_its_damage_under_a_bilinear_filter_from_half_to_eight_times() {
    let shown = [
        // The reviewer's case: a buffer of 10 by 10 on 10 by 10 units, k the view's scale.
        Shown {
            place: Rect::new(1.0, 2.0, 10.0, 10.0),
            buffer: (10, 10),
            source: None,
            transform: Transform::Normal,
        },
        // A viewport's source at fractions of a texel, turned a quarter, on a surface of other
        // proportions: k differs on each axis.
        Shown {
            place: Rect::new(2.5, 1.25, 10.0, 6.0),
            buffer: (16, 12),
            source: Some(BufferSourceRect {
                x: 3.5,
                y: 2.25,
                w: 7.0,
                h: 5.5,
            }),
            transform: Transform::Rotate90,
        },
        // A source off the buffer's edges by half a texel, flipped and turned.
        Shown {
            place: Rect::new(0.4, 0.7, 7.3, 9.1),
            buffer: (12, 9),
            source: Some(BufferSourceRect {
                x: 0.5,
                y: 1.0,
                w: 11.0,
                h: 7.5,
            }),
            transform: Transform::Flipped270,
        },
    ];
    let counts = [
        60u16, 90, 120, 150, 180, 210, 240, 300, 360, 390, 420, 480, 600, 720, 840, 960,
    ];
    let mut outside = Vec::new();
    for (index, case) in shown.iter().enumerate() {
        for count in counts {
            let mut stage = Stage::new();
            let root = stage.root;
            let surface = stage.surface(root, case.place, 1, case.buffer);
            stage.batch.set_source(surface, case.source);
            stage.batch.set_buffer_transform(surface, case.transform);
            stage.apply();
            let view = stage.view(128, 128, count);
            let list = latch(&mut stage.scene, view, 1);
            let reads = bilinear_reads(
                entry_of(&list, surface).expect("drawn"),
                case.buffer.0,
                case.buffer.1,
            );
            give_back(&mut stage.scene, list);
            let mut generation = 1;
            for ty in 0..case.buffer.1 {
                for tx in 0..case.buffer.0 {
                    generation += 1;
                    stage
                        .batch
                        .damage_surface(surface, generation, &[buffer_rect(tx, ty, 1, 1)]);
                    stage.apply();
                    let mut effects = yuna_scene::Effects::new();
                    let list =
                        match stage
                            .scene
                            .latch(view, yuna_types::FrameId(generation), &mut effects)
                        {
                            Ok(yuna_scene::Latch::List(list)) => Some(list),
                            Ok(yuna_scene::Latch::Unchanged) => None,
                            other => panic!("{other:?}"),
                        };
                    let damage = list
                        .as_ref()
                        .and_then(|list| entry_of(list, surface)?.damage);
                    let view_damage = list.as_ref().map(damage_rects).unwrap_or_default();
                    for &(x, y) in reads.get(&(tx, ty)).map_or(&[][..], Vec::as_slice) {
                        let in_entry = damage.is_some_and(|rect| common::contains(&rect, x, y));
                        if !in_entry || !common::in_rects(&view_damage, x, y) {
                            outside.push(format!(
                                "surface {index} at {count} 120ths: texel ({tx}, {ty}) moves \
                                 pixel ({x}, {y}), outside {damage:?}"
                            ));
                        }
                    }
                    if let Some(list) = list {
                        give_back(&mut stage.scene, list);
                    }
                }
            }
        }
    }
    assert!(
        outside.is_empty(),
        "{} pixels outside the damage, the first: {:#?}",
        outside.len(),
        &outside[..outside.len().min(8)]
    );
}

/// A buffer the scene takes turned by `Rotate90`, a quarter turn counter-clockwise onto its
/// surface: its top row runs up the surface's left side, its top-left texel at the bottom-left
/// pixel and its top-right texel at the top-left one. A client's `wl_surface.set_buffer_transform`
/// of a quarter turn names the opposite turn: the core passes `Rotate270` for it.
#[test]
fn a_buffer_turned_rotate90_as_the_scene_takes_it_turns_a_quarter_counter_clockwise() {
    let mut stage = Stage::new();
    let root = stage.root;
    let surface = stage.surface(root, Rect::new(0.0, 0.0, 2.0, 4.0), 1, (4, 2));
    stage
        .batch
        .set_buffer_transform(surface, Transform::Rotate90);
    stage.apply();
    let view = stage.view(8, 8, 120);
    let list = latch(&mut stage.scene, view, 1);
    let entry = entry_of(&list, surface).expect("drawn");
    assert_eq!(entry.transform, Transform::Rotate90);
    assert_eq!(
        (entry.destination.width, entry.destination.height),
        (2, 4),
        "the buffer's width runs down the surface"
    );
    give_back(&mut stage.scene, list);
    let mut generation = 1;
    // Texel (x, y) of the buffer, 4 by 2, and the pixel it lands on.
    for ((x, y), landing) in [
        ((0, 0), (0, 3)),
        ((3, 0), (0, 0)),
        ((0, 1), (1, 3)),
        ((3, 1), (1, 0)),
        ((1, 0), (0, 2)),
    ] {
        generation += 1;
        stage
            .batch
            .damage_surface(surface, generation, &[buffer_rect(x, y, 1, 1)]);
        stage.apply();
        let list = latch(&mut stage.scene, view, generation);
        assert_eq!(
            entry_of(&list, surface).and_then(|entry| entry.damage),
            Some(pixels(landing.0, landing.1, 1, 1)),
            "texel ({x}, {y})"
        );
        give_back(&mut stage.scene, list);
    }
}
