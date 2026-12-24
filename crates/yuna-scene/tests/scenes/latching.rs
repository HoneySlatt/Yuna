//! The latch: nothing changed returns at once, a view with its frames in flight out is busy, a list
//! carries its frame, a group outside the view is not drawn, and ordered groups give what a plain
//! walk gives. (That the walk skips a group outside whole and finds a strip's first visible child by
//! binary search, counted in nodes visited, is a unit test: `src/tests.rs`.)

use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use yuna_scene::{Axis, Damage, Effects, Latch, NodeId};
use yuna_types::{FrameId, Point, Rect, Size};

use crate::common::{
    self, Stage, colour, give_back, latch, latch_and_return, latch_unchanged,
};

#[test]
fn nothing_changed_returns_unchanged_without_walking() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(20, 20, 120);
    let first = latch(&mut stage.scene, view, 1);
    stage.batch.set_colour(fill, colour(1));
    stage.apply();
    give_back(&mut stage.scene, first);
    let second = latch(&mut stage.scene, view, 2);
    // Its one frame in flight is out: a walk would find the view busy. With no batch since, it
    // returns at once.
    latch_unchanged(&mut stage.scene, view);
    // A batch that changes nothing the view shows: the walk finds nothing changed.
    give_back(&mut stage.scene, second);
    stage.batch.set_position(fill, Point { x: 0.0, y: 0.0 });
    stage.apply();
    latch_unchanged(&mut stage.scene, view);
}

#[test]
fn a_view_with_its_frames_in_flight_out_is_busy() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    // One frame in flight: one list out makes it busy, though its pool holds another.
    let view = stage.view(20, 20, 120);
    let mut effects = Effects::new();
    let out = latch(&mut stage.scene, view, 1);
    stage.batch.set_colour(fill, colour(7));
    stage.apply();
    assert!(matches!(
        stage.scene.latch(view, FrameId(2), &mut effects),
        Ok(Latch::Busy)
    ));
    give_back(&mut stage.scene, out);
    assert!(matches!(
        stage.scene.latch(view, FrameId(3), &mut effects),
        Ok(Latch::List(_))
    ));
}

#[test]
fn a_view_to_be_drawn_whole_gives_a_whole_list_though_nothing_changed() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(20, 20, 120);
    latch_and_return(&mut stage.scene, view, 1);
    latch_unchanged(&mut stage.scene, view);

    stage.scene.draw_whole(view).expect("the view is there");
    let whole = latch(&mut stage.scene, view, 2);
    assert!(matches!(whole.damage(1), Damage::Whole));
    give_back(&mut stage.scene, whole);
    // Once: the next latch finds nothing changed again.
    latch_unchanged(&mut stage.scene, view);

    // Its ages start again there: a buffer two lists old holds a drawing from before it.
    stage.batch.set_colour(fill, colour(3));
    stage.apply();
    let next = latch(&mut stage.scene, view, 3);
    assert!(matches!(next.damage(1), Damage::Rects(_)));
    assert!(matches!(next.damage(2), Damage::Whole));
    give_back(&mut stage.scene, next);
}

#[test]
fn a_view_to_be_drawn_whole_while_its_list_is_out_waits_for_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(20, 20, 120);
    let out = latch(&mut stage.scene, view, 1);
    stage.scene.draw_whole(view).expect("the view is there");
    let mut effects = Effects::new();
    assert!(matches!(
        stage.scene.latch(view, FrameId(2), &mut effects),
        Ok(Latch::Busy)
    ));
    give_back(&mut stage.scene, out);
    let whole = latch(&mut stage.scene, view, 3);
    assert!(matches!(whole.damage(1), Damage::Whole));
    give_back(&mut stage.scene, whole);
}

#[test]
fn no_view_is_drawn_whole_once_removed() {
    let mut stage = Stage::new();
    let view = stage.view(20, 20, 120);
    stage
        .scene
        .remove_view(view)
        .expect("the view is there");
    assert!(stage.scene.draw_whole(view).is_err());
}

#[test]
fn a_list_carries_its_frame() {
    let mut stage = Stage::new();
    let root = stage.root;
    stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 42);
    assert_eq!(list.frame(), FrameId(42));
    assert_eq!(list.view(), view);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_group_outside_the_view_is_not_drawn_nor_what_it_holds() {
    let mut stage = Stage::new();
    let root = stage.root;
    let outside = stage.group(root, Rect::new(300.0, 0.0, 100.0, 100.0));
    // Its child reaches back into the view, but a group's box bounds what it holds.
    let child = stage.fill(outside, Rect::new(-300.0, 0.0, 400.0, 10.0));
    let inside = stage.fill(root, Rect::new(0.0, 50.0, 10.0, 10.0));
    stage.apply();
    let view = stage.view(100, 100, 120);
    let list = latch(&mut stage.scene, view, 1);
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [inside]);
    assert!(!nodes.contains(&child));
    give_back(&mut stage.scene, list);
}

/// One change of a strip's children, as drawn: a column moved, a column resized, a column added,
/// one removed, the camera moved.
#[derive(Debug, Clone)]
enum StripChange {
    Move { column: u8, x: i16 },
    Resize { column: u8, width: u8 },
    Add { x: i16, width: u8 },
    Remove { column: u8 },
    Camera { x: i16 },
}

fn strip_change() -> impl Strategy<Value = StripChange> {
    prop_oneof![
        4 => (any::<u8>(), -200i16..600).prop_map(|(column, x)| StripChange::Move { column, x }),
        2 => (any::<u8>(), 0u8..120).prop_map(|(column, width)| StripChange::Resize { column, width }),
        2 => (-200i16..600, 0u8..120).prop_map(|(x, width)| StripChange::Add { x, width }),
        1 => any::<u8>().prop_map(|column| StripChange::Remove { column }),
        2 => (-300i16..300).prop_map(|x| StripChange::Camera { x }),
    ]
}

/// Two scenes alike but for their strip, ordered in one and not in the other, changed alike.
/// After each change a view of each must draw the same columns at the same places.
#[test]
fn an_ordered_strip_draws_what_a_plain_group_draws() {
    let mut runner = TestRunner::new(Config {
        cases: common::cases(256),
        failure_persistence: None,
        ..Config::default()
    });
    // A strip of a few columns, or of more than one chunk of a group's children (128).
    let column = || (-200i16..600, 1u8..120);
    let strategy = (
        prop_oneof![
            3 => proptest::collection::vec(column(), 1..40),
            1 => proptest::collection::vec(column(), 129..300),
        ],
        proptest::collection::vec(strip_change(), 1..40),
    );
    runner
        .run(&strategy, |(columns, changes)| {
            let mut scenes = [Stage::new(), Stage::new()];
            let mut strips = Vec::new();
            let mut nodes: Vec<[NodeId; 2]> = Vec::new();
            for (index, stage) in scenes.iter_mut().enumerate() {
                let root = stage.root;
                let strip = stage.group(root, Rect::new(0.0, 0.0, 2_000.0, 20.0));
                if index == 0 {
                    stage.batch.set_axis(strip, Some(Axis::Horizontal));
                }
                strips.push(strip);
            }
            let add = |scenes: &mut [Stage; 2], strips: &[NodeId], x: i16, width: u8| {
                let mut pair = Vec::new();
                for (stage, strip) in scenes.iter_mut().zip(strips) {
                    let node = stage.fill(
                        *strip,
                        Rect::new(f64::from(x) / 2.0, 0.0, f64::from(width), 10.0),
                    );
                    pair.push(node);
                }
                [pair[0], pair[1]]
            };
            for (x, width) in &columns {
                nodes.push(add(&mut scenes, &strips, *x, *width));
            }
            for stage in scenes.iter_mut() {
                stage.apply();
            }
            for (step, change) in changes.iter().enumerate() {
                match *change {
                    StripChange::Move { column, x } if !nodes.is_empty() => {
                        let pair = nodes[usize::from(column) % nodes.len()];
                        for (stage, node) in scenes.iter_mut().zip(pair) {
                            stage.batch.set_position(
                                node,
                                Point {
                                    x: f64::from(x) / 2.0,
                                    y: 0.0,
                                },
                            );
                        }
                    }
                    StripChange::Resize { column, width } if !nodes.is_empty() => {
                        let pair = nodes[usize::from(column) % nodes.len()];
                        for (stage, node) in scenes.iter_mut().zip(pair) {
                            stage.batch.set_size(
                                node,
                                Size {
                                    w: f64::from(width),
                                    h: 10.0,
                                },
                            );
                        }
                    }
                    StripChange::Add { x, width } => {
                        nodes.push(add(&mut scenes, &strips, x, width))
                    }
                    StripChange::Remove { column } if !nodes.is_empty() => {
                        let pair = nodes.remove(usize::from(column) % nodes.len());
                        for (stage, node) in scenes.iter_mut().zip(pair) {
                            stage.batch.destroy(node);
                        }
                    }
                    StripChange::Camera { x } => {
                        for (stage, strip) in scenes.iter_mut().zip(&strips) {
                            stage.batch.set_position(
                                *strip,
                                Point {
                                    x: f64::from(x) / 4.0,
                                    y: 0.0,
                                },
                            );
                        }
                    }
                    _ => {}
                }
                // A new view of each scene draws all it shows, whatever an earlier view's record
                // says: the two scenes order their columns differently, so what each hides from
                // its damage differs, but never what each draws.
                let mut drawn = Vec::new();
                for stage in scenes.iter_mut() {
                    stage.apply();
                    let view = stage.view(100, 20, 150);
                    let mut effects = Effects::new();
                    let places = match stage.scene.latch(view, FrameId(step as u64), &mut effects) {
                        Ok(Latch::List(list)) => {
                            let places: Vec<(
                                NodeId,
                                yuna_types::DeviceRect,
                                yuna_types::PixelRect,
                            )> = list
                                .entries()
                                .iter()
                                .map(|entry| (entry.node, entry.destination, entry.visible))
                                .collect();
                            stage.scene.return_list(list, &mut effects);
                            Some(places)
                        }
                        other => return Err(TestCaseError::fail(format!("{other:?}"))),
                    };
                    stage.scene.remove_view(view).expect("the view");
                    drawn.push(places);
                }
                // The same nodes at the same places, whatever their order.
                let by_pair = |places: &Option<
                    Vec<(NodeId, yuna_types::DeviceRect, yuna_types::PixelRect)>,
                >,
                               side: usize| {
                    places.as_ref().map(|places| {
                        let mut found: Vec<(usize, i32, u32, yuna_types::PixelRect)> = places
                            .iter()
                            .map(|(node, destination, visible)| {
                                let index = nodes
                                    .iter()
                                    .position(|pair| pair[side] == *node)
                                    .unwrap_or(usize::MAX);
                                (index, destination.x, destination.width, *visible)
                            })
                            .collect();
                        found.sort_by_key(|found| (found.0, found.1));
                        found
                    })
                };
                prop_assert_eq!(
                    by_pair(&drawn[0], 0),
                    by_pair(&drawn[1], 1),
                    "step {}",
                    step
                );
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_view_with_a_bad_configuration_or_an_unknown_id_is_refused() {
    let mut stage = Stage::new();
    let root = stage.root;
    let handed = stage.id();
    let good = common::config(root, 20, 20, 120);
    let refused = |stage: &mut Stage, config: yuna_scene::ViewConfig| stage.scene.add_view(config);
    assert_eq!(
        refused(
            &mut stage,
            yuna_scene::ViewConfig {
                root: handed,
                ..good
            }
        ),
        Err(yuna_scene::ViewRefusal::UnknownRoot)
    );
    assert_eq!(
        refused(
            &mut stage,
            yuna_scene::ViewConfig {
                origin: Point {
                    x: f64::NAN,
                    y: 0.0
                },
                ..good
            }
        ),
        Err(yuna_scene::ViewRefusal::InvalidOrigin)
    );
    // Past the device limit, 2^30 pixels, a view would cut entries inside itself.
    let past_the_limit = (1 << 30) + 1;
    for (width, height) in [
        (0, 20),
        (20, 0),
        (u32::MAX, 20),
        (past_the_limit, 20),
        (20, past_the_limit),
    ] {
        assert_eq!(
            refused(
                &mut stage,
                yuna_scene::ViewConfig {
                    width,
                    height,
                    ..good
                }
            ),
            Err(yuna_scene::ViewRefusal::InvalidSize)
        );
    }
    assert_eq!(
        refused(
            &mut stage,
            yuna_scene::ViewConfig {
                frames_in_flight: 0,
                ..good
            }
        ),
        Err(yuna_scene::ViewRefusal::InvalidFramesInFlight)
    );
    let view = stage.scene.add_view(good).expect("a good view");
    stage.scene.remove_view(view).expect("the view");
    let mut effects = Effects::new();
    assert_eq!(
        stage.scene.latch(view, FrameId(1), &mut effects).err(),
        Some(yuna_scene::UnknownView)
    );
    assert_eq!(stage.scene.remove_view(view), Err(yuna_scene::UnknownView));
    assert_eq!(stage.scene.lists_out(view), None);
}
