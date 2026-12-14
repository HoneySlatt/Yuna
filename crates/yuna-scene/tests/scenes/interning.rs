//! Colour descriptions interned (ADR-0186): equal ones share one index, the count falls when
//! nodes go, and the 257th distinct one makes its node inert, never drawn in another's colours.

use yuna_scene::{Bound, DESCRIPTIONS, Inert, NodeId, NodeState};
use yuna_types::Rect;

use crate::common::{Stage, description, entry_of, give_back, latch};

#[test]
fn equal_descriptions_on_two_nodes_share_one_index() {
    let mut stage = Stage::new();
    let root = stage.root;
    let a = stage.fill(root, Rect::new(0.0, 0.0, 5.0, 5.0));
    let b = stage.fill(root, Rect::new(5.0, 0.0, 5.0, 5.0));
    let c = stage.fill(root, Rect::new(10.0, 0.0, 5.0, 5.0));
    stage.batch.set_description(a, Some(&description(1)));
    stage.batch.set_description(b, Some(&description(1)));
    stage.batch.set_description(c, Some(&description(2)));
    stage.apply();
    assert_eq!(stage.scene.descriptions_in_use(), 2);
    let view = stage.view(20, 10, 120);
    let list = latch(&mut stage.scene, view, 1);
    let index = |node| entry_of(&list, node).and_then(|entry| entry.description);
    assert_eq!(index(a), index(b));
    assert_ne!(index(a), index(c));
    assert_eq!(
        list.description(index(a).expect("one")),
        Some(&description(1))
    );
    assert_eq!(
        list.description(index(c).expect("one")),
        Some(&description(2))
    );
    give_back(&mut stage.scene, list);
}

#[test]
fn the_count_falls_when_the_nodes_that_use_a_description_go() {
    let mut stage = Stage::new();
    let root = stage.root;
    let a = stage.fill(root, Rect::new(0.0, 0.0, 5.0, 5.0));
    let b = stage.fill(root, Rect::new(5.0, 0.0, 5.0, 5.0));
    stage.batch.set_description(a, Some(&description(1)));
    stage.batch.set_description(b, Some(&description(1)));
    stage.apply();
    stage.batch.destroy(a);
    stage.apply();
    assert_eq!(stage.scene.descriptions_in_use(), 1);
    stage.batch.set_description(b, None);
    stage.apply();
    assert_eq!(stage.scene.descriptions_in_use(), 0);
}

#[test]
fn the_257th_distinct_description_makes_its_node_inert_never_drawn_in_anothers_colours() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fills: Vec<NodeId> = (0..DESCRIPTIONS as u32 + 1)
        .map(|index| {
            let fill = stage.fill(
                root,
                Rect::new(f64::from(index % 20), f64::from(index / 20), 1.0, 1.0),
            );
            stage.batch.set_description(fill, Some(&description(index)));
            fill
        })
        .collect();
    stage.apply();
    let last = fills[DESCRIPTIONS];
    assert_eq!(
        stage.effects.inert(),
        &[Inert {
            node: last,
            bound: Bound::Descriptions
        }]
    );
    assert_eq!(stage.scene.node_state(last), NodeState::Inert);
    assert_eq!(stage.scene.descriptions_in_use(), DESCRIPTIONS);
    let view = stage.view(20, 20, 120);
    let list = latch(&mut stage.scene, view, 1);
    assert!(entry_of(&list, last).is_none(), "never drawn");
    for (index, fill) in fills.iter().take(DESCRIPTIONS).enumerate() {
        let entry = entry_of(&list, *fill).expect("drawn");
        let shown = list.description(entry.description.expect("one"));
        assert_eq!(shown, Some(&description(index as u32)), "its own colours");
    }
    give_back(&mut stage.scene, list);
    // A node gone frees its index: a new node's new description fits.
    stage.batch.destroy(fills[0]);
    let newer = stage.fill(root, Rect::new(19.0, 19.0, 1.0, 1.0));
    stage
        .batch
        .set_description(newer, Some(&description(9_999)));
    stage.apply();
    assert!(stage.effects.inert().is_empty());
    let list = latch(&mut stage.scene, view, 2);
    let entry = entry_of(&list, newer).expect("drawn");
    assert_eq!(
        list.description(entry.description.expect("one")),
        Some(&description(9_999))
    );
    give_back(&mut stage.scene, list);
}
