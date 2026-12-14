//! Placement (ADR-0187) at scales 1, 1.25 and 1.5: a window's corner snapped once from its
//! position summed down the tree, halves going up, an exact half at a negative position too; two
//! subsurfaces of 37 units side by side at 1.25 sharing their edge; a window moving by fractions
//! keeping the sizes of what it holds. Today's placement, which the held captures pin
//! (`crates/yuna/tests/headless/captures_held/scenes.rs`), reproduced in the scene: a Wayland
//! window's root surface at its corner minus its geometry offset rounded up, at its content's
//! size; its subsurfaces by their edges from the root surface's corner; an X11 window's far edges
//! rounded once from its corner.

use yuna_scene::{NodeId, Placement};
use yuna_types::{DeviceRect, Point, Rect};

use crate::common::{self, Stage, entry_of, give_back, latch};

/// A window: a group that snaps its corner, at `x` under `parent`, holding two fills side by side,
/// `width` units each.
fn window(stage: &mut Stage, parent: NodeId, x: f64, width: f64) -> (NodeId, NodeId, NodeId) {
    let group = stage.group(parent, Rect::new(x, 3.0, 2.0 * width, 20.0));
    stage.batch.set_snaps_corner(group, true);
    let left = stage.fill(group, Rect::new(0.0, 0.0, width, 20.0));
    let right = stage.fill(group, Rect::new(width, 0.0, width, 20.0));
    (group, left, right)
}

/// The destinations of `nodes` after latching a 200 by 50 view at `count` 120ths.
fn places(stage: &mut Stage, count: u16, nodes: &[NodeId]) -> Vec<DeviceRect> {
    let view = stage.view(200, 50, count);
    let list = latch(&mut stage.scene, view, 1);
    let places = nodes
        .iter()
        .map(|node| entry_of(&list, *node).expect("drawn").destination)
        .collect();
    give_back(&mut stage.scene, list);
    stage.scene.remove_view(view).expect("the view");
    places
}

#[test]
fn a_windows_corner_is_snapped_once_from_its_position_summed_in_floats() {
    for (count, scale) in [(120u16, 1.0), (150, 1.25), (180, 1.5)] {
        let mut stage = Stage::new();
        let root = stage.root;
        // A workspace offset by a fraction, not snapped, and a window inside it.
        let workspace = stage.group(root, Rect::new(0.3, 0.0, 1_000.0, 100.0));
        let (_, left, _) = window(&mut stage, workspace, 10.3, 10.0);
        stage.apply();
        let [place] = places(&mut stage, count, &[left])[..] else {
            panic!("one place");
        };
        // Snapped once from 10.6, not 0.3 and 10.3 rounded each.
        let expected = (10.6f64 * scale + 0.5).floor() as i32;
        assert_eq!(place.x, expected, "at scale {scale}");
    }
}

#[test]
fn an_exact_half_rounds_up_even_at_a_negative_position() {
    for (count, x, expected) in [
        (120u16, 2.5, 3),
        (120, -2.5, -2),
        (150, -0.4, 0),
        (150, 8.4, 11),
        (180, -1.0, -1),
        (180, -5.0 / 3.0, -2),
    ] {
        let mut stage = Stage::new();
        let root = stage.root;
        let (_, left, _) = window(&mut stage, root, x, 10.0);
        stage.apply();
        let place = places(&mut stage, count, &[left])[0];
        assert_eq!(place.x, expected, "{x} at {count} 120ths");
    }
    // `f64::round` would take −2.5 to −3: the named exception of ADR-0187.
    assert_eq!((-2.5f64).round(), -3.0);
}

#[test]
fn two_subsurfaces_of_37_units_at_1_25_leave_no_seam_and_do_not_overlap() {
    for eighths in 0..16 {
        let x = 10.0 + f64::from(eighths) / 8.0;
        let mut stage = Stage::new();
        let root = stage.root;
        let (_, left, right) = window(&mut stage, root, x, 37.0);
        stage.apply();
        let [left, right] = places(&mut stage, 150, &[left, right])[..] else {
            panic!("two places");
        };
        assert_eq!(
            i64::from(left.x) + i64::from(left.width),
            i64::from(right.x),
            "at {x}: neither a seam nor an overlap"
        );
    }
}

#[test]
fn a_window_moving_by_fractions_keeps_the_sizes_of_what_it_holds() {
    for count in [150u16, 180] {
        let mut stage = Stage::new();
        let root = stage.root;
        let (group, left, right) = window(&mut stage, root, 10.0, 37.0);
        stage.apply();
        let view = stage.view(200, 50, count);
        let mut seen: Option<(u32, u32, i32)> = None;
        for step in 0..=40u32 {
            let x = 10.0 + f64::from(step) * 0.05;
            let frame = u64::from(step);
            stage.batch.set_position(group, Point { x, y: 3.0 });
            stage.apply();
            let mut effects = yuna_scene::Effects::new();
            let list = match stage
                .scene
                .latch(view, yuna_types::FrameId(frame), &mut effects)
            {
                Ok(yuna_scene::Latch::List(list)) => list,
                // A step that moves nothing by a whole pixel draws nothing new.
                Ok(yuna_scene::Latch::Unchanged) => continue,
                other => panic!("{other:?}"),
            };
            let l = entry_of(&list, left).expect("drawn").destination;
            let r = entry_of(&list, right).expect("drawn").destination;
            let shape = (l.width, r.width, r.x - l.x);
            assert_eq!(*seen.get_or_insert(shape), shape, "at {x}, {count} 120ths");
            give_back(&mut stage.scene, list);
        }
    }
}

// ----- The held captures' placement -----

/// The first column of the held captures: a window's group of 136 by 148 units at (16, 16), on
/// whole pixels at 1, 1.25 and 1.5.
fn column(stage: &mut Stage) -> NodeId {
    let root = stage.root;
    let window = stage.group(root, Rect::new(16.0, 16.0, 136.0, 148.0));
    stage.batch.set_snaps_corner(window, true);
    window
}

/// The buffer a client following its fractional scale draws for `units`: its size × the scale,
/// rounded, as `wp_fractional_scale_v1` has it.
fn buffer_for(units: (f64, f64), count: u16) -> (u32, u32) {
    let scale = f64::from(count) / 120.0;
    (
        (units.0 * scale).round() as u32,
        (units.1 * scale).round() as u32,
    )
}

/// A surface at `place` under `window`, placed as `placement` says, with a buffer drawn at the
/// view's scale.
fn surface_in(
    stage: &mut Stage,
    window: NodeId,
    place: Rect,
    placement: Placement,
    buffer: u64,
    count: u16,
) -> NodeId {
    let size = buffer_for((place.w, place.h), count);
    let surface = stage.surface(window, place, buffer, size);
    stage.batch.set_placement(surface, placement);
    surface
}

/// The held capture of the same name: a window's geometry 13 and 7 units into its root surface
/// of 160 by 164 units. Today's path puts the surface at the column's corner less the offset
/// rounded up, at its own size: at 1.25 the offset is 16.25 by 8.75 pixels, rounded up to 17 by
/// 9, the corner (3, 11); at 1.5, 19.5 by 10.5 to 20 by 11, the corner (4, 13). The column cuts
/// it, and ends at the buffer's column 187 and row 194 at 1.25, 224 and 233 at 1.5.
#[test]
fn a_wayland_window_with_a_geometry_offset() {
    for (count, view_size, destination, visible, far) in [
        (
            150u16,
            (400, 225),
            DeviceRect {
                x: 3,
                y: 11,
                width: 200,
                height: 205,
            },
            common::pixels(20, 20, 170, 185),
            (187, 194),
        ),
        (
            180,
            (480, 270),
            DeviceRect {
                x: 4,
                y: 13,
                width: 240,
                height: 246,
            },
            common::pixels(24, 24, 204, 222),
            (224, 233),
        ),
    ] {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        let surface = surface_in(
            &mut stage,
            window,
            Rect::new(-13.0, -7.0, 160.0, 164.0),
            Placement::Root,
            1,
            count,
        );
        stage.apply();
        let view = stage.view(view_size.0, view_size.1, count);
        let list = latch(&mut stage.scene, view, 1);
        let entry = entry_of(&list, surface).expect("drawn");
        assert_eq!(entry.destination, destination, "at {count} 120ths");
        assert_eq!(entry.visible, visible, "the column, at {count} 120ths");
        let ends = (
            i64::from(visible.x + visible.width) - i64::from(destination.x),
            i64::from(visible.y + visible.height) - i64::from(destination.y),
        );
        assert_eq!(ends, far, "the buffer's pixels the column ends at");
        give_back(&mut stage.scene, list);
    }
}

/// The held capture of the same name: a window drawn pixel for pixel, its root surface at its
/// corner, and three subsurfaces of 37 by 29 units at (13, 11), (50, 11) and (13, 40), two side by
/// side and one below, touching. Each edge is rounded from the root surface's corner: at 1.25,
/// the corner (20, 20), the first spans x 36 to 83 and y 34 to 70, the second x 83 to 129, the
/// third y 70 to 106; at 1.5, the corner (24, 24), the first x 44 to 99 and y 41 to 84, the second
/// x 99 to 155, the third y 84 to 128. Neighbours share their edge: no seam, no overlap.
#[test]
fn subsurfaces_side_by_side() {
    for (count, view_size, corner, first, second, third) in [
        (
            150u16,
            (400, 225),
            (20, 20),
            (36, 83, 34, 70),
            (83, 129, 34, 70),
            (36, 83, 70, 106),
        ),
        (
            180,
            (480, 270),
            (24, 24),
            (44, 99, 41, 84),
            (99, 155, 41, 84),
            (44, 99, 84, 128),
        ),
    ] {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        let root_surface = surface_in(
            &mut stage,
            window,
            Rect::new(0.0, 0.0, 136.0, 148.0),
            Placement::Root,
            1,
            count,
        );
        let subsurfaces: Vec<NodeId> = [(13.0, 11.0), (50.0, 11.0), (13.0, 40.0)]
            .into_iter()
            .zip(2..)
            .map(|((x, y), buffer)| {
                surface_in(
                    &mut stage,
                    window,
                    Rect::new(x, y, 37.0, 29.0),
                    Placement::Edges,
                    buffer,
                    count,
                )
            })
            .collect();
        stage.apply();
        let view = stage.view(view_size.0, view_size.1, count);
        let list = latch(&mut stage.scene, view, 1);
        let edges = |node: NodeId| {
            let rect = entry_of(&list, node).expect("drawn").destination;
            (
                i64::from(rect.x),
                rect.right(),
                i64::from(rect.y),
                rect.bottom(),
            )
        };
        let root_place = entry_of(&list, root_surface).expect("drawn").destination;
        assert_eq!(
            (root_place.x, root_place.y),
            corner,
            "the root surface at the column's corner"
        );
        let [a, b, c] = [subsurfaces[0], subsurfaces[1], subsurfaces[2]].map(edges);
        assert_eq!([a, b, c], [first, second, third], "at {count} 120ths");
        assert_eq!(a.1, b.0, "side by side: neither a seam nor an overlap");
        assert_eq!(
            a.3, c.2,
            "one below the other: neither a seam nor an overlap"
        );
        give_back(&mut stage.scene, list);
    }
}

/// A subsurface of a window with a geometry offset lies by its edges from the root surface's
/// corner, as Smithay's surface element puts it, not from the window's: 13 and 11 units into the
/// root surface of the held capture's window, at 1.25 its edges are 3 + 16.25 and 3 + 62.5 across,
/// 11 + 13.75 and 11 + 50 down, rounded: x 19 to 66 and y 25 to 61, where the window's corner
/// would give x 20. At 1.5: x 24 to 79 and y 30 to 73.
#[test]
fn subsurfaces_of_a_window_with_a_geometry_offset_lie_from_its_root_surface() {
    for (count, expected) in [(150u16, (19, 66, 25, 61)), (180, (24, 79, 30, 73))] {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        surface_in(
            &mut stage,
            window,
            Rect::new(-13.0, -7.0, 160.0, 164.0),
            Placement::Root,
            1,
            count,
        );
        let subsurface = surface_in(
            &mut stage,
            window,
            Rect::new(0.0, 4.0, 37.0, 29.0),
            Placement::Edges,
            2,
            count,
        );
        stage.apply();
        let view = stage.view(480, 270, count);
        let list = latch(&mut stage.scene, view, 1);
        let rect = entry_of(&list, subsurface).expect("drawn").destination;
        assert_eq!(
            (
                i64::from(rect.x),
                rect.right(),
                i64::from(rect.y),
                rect.bottom()
            ),
            expected,
            "at {count} 120ths"
        );
        give_back(&mut stage.scene, list);
    }
}

/// XWayland's scale in the held capture: X11 pixels per logical unit.
const X11_SCALE: f64 = 1.5;

/// An X11 window's surface of 228 by 238 X11 pixels in its window, its geometry `offset` X11
/// pixels into it, in logical units at XWayland's scale `x11_scale`; the held capture's offset is
/// 13 and 7, at 1.5.
fn x11_surface_at(stage: &mut Stage, window: NodeId, offset: (f64, f64), x11_scale: f64) -> NodeId {
    let place = Rect::new(
        -offset.0 / x11_scale,
        -offset.1 / x11_scale,
        228.0 / x11_scale,
        238.0 / x11_scale,
    );
    let surface = stage.surface(window, place, 1, (228, 238));
    stage.batch.set_placement(surface, Placement::X11);
    surface
}

/// The held capture of the same name: an X11 window whose client sets `_GTK_FRAME_EXTENTS` of 13
/// and 7 X11 pixels before its geometry, at XWayland's scale 1.5. At 1.5 its surface is copied
/// texel for texel from (11, 17), 228 by 238. At 1.25 an X11 pixel is 5/6 of a pixel: the surface
/// lies at its corner less 10.83 and 5.83 rounded up, at (9, 14), on 11 + round(215 × 5/6) = 190
/// by 6 + round(231 × 5/6) = 199 pixels, each far edge rounded once from the window's corner,
/// 192.5 rounded up.
#[test]
fn an_x11_window_with_a_geometry_offset() {
    for (count, view_size, destination, visible) in [
        (
            150u16,
            (400, 225),
            DeviceRect {
                x: 9,
                y: 14,
                width: 190,
                height: 199,
            },
            common::pixels(20, 20, 170, 185),
        ),
        (
            180,
            (480, 270),
            DeviceRect {
                x: 11,
                y: 17,
                width: 228,
                height: 238,
            },
            common::pixels(24, 24, 204, 222),
        ),
    ] {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        let surface = x11_surface_at(&mut stage, window, (13.0, 7.0), X11_SCALE);
        stage.apply();
        let view = stage.view(view_size.0, view_size.1, count);
        let list = latch(&mut stage.scene, view, 1);
        let entry = entry_of(&list, surface).expect("drawn");
        assert_eq!(entry.destination, destination, "at {count} 120ths");
        assert_eq!(entry.visible, visible, "the column, at {count} 120ths");
        give_back(&mut stage.scene, list);
    }
}

/// An X11 window whose offset is under half a pixel at 1.25, 11 and 5 X11 pixels, 9.17 and 4.17
/// pixels: rounded up all the same, as today's rule has it, to 10 and 5, the surface at (10, 15)
/// where its edges rounded would put it at (11, 16). Its far edges are rounded once from the
/// window's corner: 20 + round(217 × 5/6) = 201 and 20 + round(233 × 5/6) = 214, so 191 by 199
/// pixels. At 1.5 it is copied texel for texel from (13, 19).
#[test]
fn an_x11_windows_offset_is_rounded_up_even_under_half_a_pixel() {
    for (count, destination) in [
        (
            150u16,
            DeviceRect {
                x: 10,
                y: 15,
                width: 191,
                height: 199,
            },
        ),
        (
            180,
            DeviceRect {
                x: 13,
                y: 19,
                width: 228,
                height: 238,
            },
        ),
    ] {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        let surface = x11_surface_at(&mut stage, window, (11.0, 5.0), X11_SCALE);
        stage.apply();
        let view = stage.view(480, 270, count);
        let list = latch(&mut stage.scene, view, 1);
        assert_eq!(
            entry_of(&list, surface).expect("drawn").destination,
            destination,
            "at {count} 120ths"
        );
        give_back(&mut stage.scene, list);
    }
}

/// At XWayland's own scale, an X11 window is copied texel for texel whatever its offset, though
/// its place in logical units is a division `f64` does not hold: at 1.75, 29 / 1.75 × 1.75 is
/// 29.000000000000004, which rounded up without a tolerance would put the surface a pixel off.
#[test]
fn an_x11_window_at_xwaylands_scale_lies_texel_for_texel_whatever_its_offset() {
    let mut wrong = Vec::new();
    for offset in 0..64u32 {
        let mut stage = Stage::new();
        let window = column(&mut stage);
        let at = f64::from(offset);
        let surface = x11_surface_at(&mut stage, window, (at, at), 1.75);
        stage.apply();
        let view = stage.view(560, 315, 210);
        let list = latch(&mut stage.scene, view, 1);
        let corner = 28 - offset as i32;
        let expected = DeviceRect {
            x: corner,
            y: corner,
            width: 228,
            height: 238,
        };
        let drawn = entry_of(&list, surface).expect("drawn").destination;
        if drawn != expected {
            wrong.push((offset, drawn));
        }
        give_back(&mut stage.scene, list);
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A Wayland window with a geometry offset and a subsurface, and an X11 window beside it, moved
/// together by twentieths of a unit: each surface keeps its size in pixels, and the subsurface
/// its place against the root surface.
#[test]
fn a_window_with_a_root_surface_moving_by_fractions_keeps_every_inner_size() {
    for count in [150u16, 180] {
        let mut stage = Stage::new();
        let root = stage.root;
        let desktop = stage.group(root, Rect::new(0.0, 0.0, 1_000.0, 500.0));
        let wayland = stage.group(desktop, Rect::new(16.0, 16.0, 136.0, 148.0));
        stage.batch.set_snaps_corner(wayland, true);
        let root_surface = surface_in(
            &mut stage,
            wayland,
            Rect::new(-13.0, -7.0, 160.0, 164.0),
            Placement::Root,
            1,
            count,
        );
        let subsurface = surface_in(
            &mut stage,
            wayland,
            Rect::new(0.0, 4.0, 37.0, 29.0),
            Placement::Edges,
            2,
            count,
        );
        let x11 = stage.group(desktop, Rect::new(168.0, 16.0, 136.0, 148.0));
        stage.batch.set_snaps_corner(x11, true);
        let x11_surface = x11_surface_at(&mut stage, x11, (11.0, 5.0), X11_SCALE);
        stage.apply();
        let view = stage.view(640, 360, count);
        let mut seen = None;
        for step in 0..=40u32 {
            let x = f64::from(step) * 0.05;
            stage.batch.set_position(desktop, Point { x, y: x / 3.0 });
            stage.apply();
            let mut effects = yuna_scene::Effects::new();
            let list =
                match stage
                    .scene
                    .latch(view, yuna_types::FrameId(u64::from(step)), &mut effects)
                {
                    Ok(yuna_scene::Latch::List(list)) => list,
                    Ok(yuna_scene::Latch::Unchanged) => continue,
                    other => panic!("{other:?}"),
                };
            let place = |node: NodeId| entry_of(&list, node).expect("drawn").destination;
            let (r, s, w) = (place(root_surface), place(subsurface), place(x11_surface));
            let shape = (
                (r.width, r.height),
                (s.width, s.height, s.x - r.x, s.y - r.y),
                (w.width, w.height),
            );
            assert_eq!(*seen.get_or_insert(shape), shape, "at {x}, {count} 120ths");
            give_back(&mut stage.scene, list);
        }
    }
}
