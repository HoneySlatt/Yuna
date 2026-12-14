//! Placement (ADR-0187) at scales 1, 1.25 and 1.5: a window's corner snapped once from its
//! position summed down the tree, halves going up, an exact half at a negative position too; two
//! subsurfaces of 37 units side by side at 1.25 sharing their edge; a window moving by fractions
//! keeping the sizes of what it holds.

use yuna_scene::NodeId;
use yuna_types::{DeviceRect, Point, Rect};

use crate::common::{Stage, entry_of, give_back, latch};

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
