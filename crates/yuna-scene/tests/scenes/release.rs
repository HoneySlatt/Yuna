//! Release in two steps (ADR-0188): each buffer released exactly once, when its last use ends:
//! a list returned; a buffer replaced while a list drawing it is out; a node destroyed with lists
//! out; a view removed with lists out; a GPU reset returning every list at once; an output turned
//! off; a session paused with lists out, returned once it resumes. A list of another scene ends
//! no use, even one at the place of a list out or of a removed view's. A property test checks
//! "exactly once" over random sequences against a plain counting model, with snapshots that hold
//! what the surfaces showed, up to their budget, and a preview, which holds nothing.

use std::collections::{HashMap, HashSet};

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use yuna_scene::{
    BufferSize, Content, Effects, Latch, NewBuffer, NodeId, RenderList, SnapshotLoad, ViewId,
    ZOrder,
};
use yuna_types::{BufferId, FrameId, Rect};

use crate::common::{self, Stage, entry_of, give_back, latch, latch_and_return};

fn buffer(id: u64) -> Option<NewBuffer> {
    Some(NewBuffer {
        id: BufferId(id),
        size: BufferSize {
            width: 4,
            height: 4,
        },
        bytes: 64,
    })
}

/// A stage with one surface showing buffer 1, and a view of it with two frames in flight.
fn one_surface() -> (Stage, NodeId, ViewId) {
    one_surface_in(Stage::new())
}

/// The same, in `stage`.
fn one_surface_in(mut stage: Stage) -> (Stage, NodeId, ViewId) {
    let root = stage.root;
    let surface = stage.surface(root, Rect::new(0.0, 0.0, 10.0, 10.0), 1, (4, 4));
    stage.apply();
    let mut config = common::config(root, 20, 20, 120);
    config.frames_in_flight = 2;
    let view = stage.scene.add_view(config).expect("a view");
    (stage, surface, view)
}

#[test]
fn a_list_returned_releases_the_buffers_only_it_held() {
    let (mut stage, surface, view) = one_surface();
    let root = stage.root;
    let second = stage.surface(root, Rect::new(10.0, 0.0, 10.0, 10.0), 2, (4, 4));
    stage.apply();
    let list = latch(&mut stage.scene, view, 1);
    assert_eq!(
        stage.scene.buffer_uses(BufferId(1)),
        2,
        "the tree's and the list's"
    );
    // The tree still shows them: returning the list releases nothing.
    assert!(give_back(&mut stage.scene, list).is_empty());
    let list = latch_after_change(&mut stage, surface, view);
    stage.batch.destroy(surface);
    stage.batch.destroy(second);
    stage.apply();
    assert!(stage.effects.released().is_empty(), "the list draws them");
    let mut released = give_back(&mut stage.scene, list);
    released.sort();
    assert_eq!(released, [BufferId(1), BufferId(2)]);
}

/// Changes `surface` so that `view` has something new, and latches it.
fn latch_after_change(stage: &mut Stage, surface: NodeId, view: ViewId) -> RenderList {
    stage.batch.set_opacity(surface, 0.75);
    stage.apply();
    latch(&mut stage.scene, view, 9)
}

#[test]
fn a_buffer_replaced_while_a_list_draws_it_is_released_when_the_list_returns() {
    let (mut stage, surface, view) = one_surface();
    let list = latch(&mut stage.scene, view, 1);
    stage.batch.set_buffer(surface, buffer(2), 2, &[]);
    stage.apply();
    assert!(
        stage.effects.released().is_empty(),
        "the list out still draws it"
    );
    assert_eq!(give_back(&mut stage.scene, list), [BufferId(1)]);
    // Replaced with no list out: released at once.
    stage.batch.set_buffer(surface, buffer(3), 3, &[]);
    stage.apply();
    assert_eq!(stage.effects.released(), &[BufferId(2)]);
}

#[test]
fn a_node_destroyed_with_lists_out_releases_its_buffer_when_the_last_returns() {
    let (mut stage, surface, view) = one_surface();
    let first = latch(&mut stage.scene, view, 1);
    stage.batch.set_opacity(surface, 0.5);
    stage.apply();
    let second = latch(&mut stage.scene, view, 2);
    stage.batch.destroy(surface);
    stage.apply();
    assert!(stage.effects.released().is_empty());
    assert!(give_back(&mut stage.scene, first).is_empty());
    assert_eq!(give_back(&mut stage.scene, second), [BufferId(1)]);
}

#[test]
fn a_view_removed_with_lists_out_still_releases_their_buffers() {
    let (mut stage, surface, view) = one_surface();
    let list = latch(&mut stage.scene, view, 1);
    stage.scene.remove_view(view).expect("the view");
    assert_eq!(stage.scene.lists_out(view), None);
    stage.batch.destroy(surface);
    stage.apply();
    assert!(stage.effects.released().is_empty());
    assert_eq!(give_back(&mut stage.scene, list), [BufferId(1)]);
}

#[test]
fn a_gpu_reset_returns_every_list_at_once_and_each_buffer_is_released_once() {
    let (mut stage, surface, view) = one_surface();
    let root = stage.root;
    let mut config = common::config(root, 20, 20, 150);
    config.frames_in_flight = 2;
    let other = stage.scene.add_view(config).expect("a view");
    let mut out = vec![
        latch(&mut stage.scene, view, 1),
        latch(&mut stage.scene, other, 1),
    ];
    stage.batch.set_opacity(surface, 0.5);
    stage.apply();
    out.push(latch(&mut stage.scene, view, 2));
    out.push(latch(&mut stage.scene, other, 2));
    stage.batch.destroy(surface);
    stage.apply();
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 4);
    // The renderer lost its GPU: it returns every list it holds, one after the other.
    let mut released = Vec::new();
    for list in out {
        released.extend(give_back(&mut stage.scene, list));
    }
    assert_eq!(released, [BufferId(1)]);
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 0);
}

#[test]
fn an_output_turned_off_leaves_its_buffers_to_the_tree() {
    let (mut stage, surface, view) = one_surface();
    latch_and_return(&mut stage.scene, view, 1);
    stage.scene.remove_view(view).expect("the view");
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1);
    stage.batch.destroy(surface);
    stage.apply();
    assert_eq!(stage.effects.released(), &[BufferId(1)]);
}

/// A session paused, the outputs kept, with both of a view's frames in flight out: the core
/// stops latching, clients keep committing and closing, and the renderer, its device taken away,
/// gives the lists back only once the session resumes; then the view latches again. Every buffer
/// is released exactly once, when its last use ends. A second view turned off while paused, its
/// lists out, ends its uses the same way.
#[test]
fn a_paused_session_returns_its_lists_later_and_each_buffer_is_released_once() {
    let (mut stage, surface, view) = one_surface();
    let root = stage.root;
    let second = stage.surface(root, Rect::new(10.0, 0.0, 10.0, 10.0), 2, (4, 4));
    stage.apply();
    let mut config = common::config(root, 20, 20, 150);
    config.frames_in_flight = 2;
    let other = stage.scene.add_view(config).expect("a view");
    let mut out = vec![
        latch(&mut stage.scene, view, 1),
        latch(&mut stage.scene, other, 1),
    ];
    stage.batch.set_opacity(surface, 0.5);
    stage.apply();
    out.push(latch(&mut stage.scene, view, 2));
    out.push(latch(&mut stage.scene, other, 2));
    assert_eq!(stage.scene.lists_out(view), Some(2));

    // Paused: nothing latches. The clients go on: a buffer replaced twice, a surface closed; the
    // second view's output is turned off.
    let mut released = Vec::new();
    stage.batch.set_buffer(surface, buffer(3), 2, &[]);
    stage.apply();
    released.extend_from_slice(stage.effects.released());
    stage.batch.set_buffer(surface, buffer(4), 3, &[]);
    stage.batch.destroy(second);
    stage.apply();
    released.extend_from_slice(stage.effects.released());
    stage.scene.remove_view(other).expect("the second view");
    assert_eq!(
        released,
        [BufferId(3)],
        "buffer 3 was never drawn; 1 and 2 are drawn by the lists out"
    );
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 4);
    assert_eq!(stage.scene.buffer_uses(BufferId(2)), 4);

    // Resumed: the renderer returns the lists, the oldest first, then the view draws again.
    for list in out {
        released.extend(give_back(&mut stage.scene, list));
    }
    assert_eq!(stage.scene.lists_out(view), Some(0));
    let list = latch(&mut stage.scene, view, 3);
    assert_eq!(
        entry_of(&list, surface).map(|entry| entry.content),
        Some(Content::Buffer {
            buffer: BufferId(4),
            size: BufferSize {
                width: 4,
                height: 4
            },
            generation: 3,
            source: yuna_types::BufferSourceRect {
                x: 0.0,
                y: 0.0,
                w: 4.0,
                h: 4.0
            },
        })
    );
    released.extend(give_back(&mut stage.scene, list));
    stage.batch.destroy(surface);
    stage.apply();
    released.extend_from_slice(stage.effects.released());
    let mut sorted = released.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [BufferId(1), BufferId(2), BufferId(3), BufferId(4)],
        "each once: {released:?}"
    );
    for id in 1..=4 {
        assert_eq!(stage.scene.buffer_uses(BufferId(id)), 0);
    }
}

#[test]
fn a_list_returned_to_another_scene_ends_no_use_there() {
    let (mut stage, _, view) = one_surface();
    let list = latch(&mut stage.scene, view, 1);
    let (mut elsewhere, _, _) = one_surface_in(Stage::elsewhere());
    let mut effects = Effects::new();
    // Another scene does not count it as out: it ends no use there.
    elsewhere.scene.return_list(list, &mut effects);
    assert!(effects.released().is_empty());
    assert_eq!(elsewhere.scene.buffer_uses(BufferId(1)), 1);
}

#[test]
fn a_list_of_a_view_this_scene_never_had_ends_no_use_here() {
    // A scene of three views, whose third's list goes to a scene with none.
    let mut home = Stage::new();
    let _ = home.view(16, 16, 120);
    let _ = home.view(16, 16, 120);
    let third = home.view(16, 16, 120);
    let root = home.root;
    home.surface(root, Rect::new(0.0, 0.0, 8.0, 8.0), 1, (8, 8));
    home.apply();
    let mut elsewhere = Stage::elsewhere();
    let root = elsewhere.root;
    elsewhere.surface(root, Rect::new(0.0, 0.0, 8.0, 8.0), 1, (8, 8));
    elsewhere.apply();
    let list = latch(&mut home.scene, third, 1);
    let mut effects = Effects::new();
    elsewhere.scene.return_list(list, &mut effects);
    assert!(effects.released().is_empty());
    assert_eq!(elsewhere.scene.buffer_uses(BufferId(1)), 1, "the tree's");
}

#[test]
fn a_list_of_another_scene_at_the_place_of_a_list_out_ends_no_use_and_takes_no_place() {
    let (mut stage, surface, view) = one_surface();
    let own = latch(&mut stage.scene, view, 1);
    // The other scene's view and list have the same place as this one's.
    let (mut elsewhere, _, other_view) = one_surface_in(Stage::elsewhere());
    let foreign = latch(&mut elsewhere.scene, other_view, 1);
    assert_eq!(foreign.view(), own.view());
    let mut effects = Effects::new();
    stage.scene.return_list(foreign, &mut effects);
    assert!(effects.released().is_empty());
    assert_eq!(
        stage.scene.buffer_uses(BufferId(1)),
        2,
        "the tree's and its own list's"
    );
    assert_eq!(stage.scene.lists_out(view), Some(1));
    // Its own list still comes home, and ends its use once.
    stage.batch.destroy(surface);
    stage.apply();
    assert!(stage.effects.released().is_empty());
    assert_eq!(give_back(&mut stage.scene, own), [BufferId(1)]);
    assert_eq!(stage.scene.lists_out(view), Some(0));
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 0);
}

#[test]
fn a_list_of_a_removed_view_ends_its_uses_once_and_another_scenes_list_none() {
    let (mut stage, surface, view) = one_surface();
    let own = latch(&mut stage.scene, view, 1);
    let (mut elsewhere, _, other_view) = one_surface_in(Stage::elsewhere());
    let foreign = latch(&mut elsewhere.scene, other_view, 1);
    stage.scene.remove_view(view).expect("the view");
    stage.batch.destroy(surface);
    stage.apply();
    assert!(stage.effects.released().is_empty(), "its own list draws it");
    // A list of another scene, of a view at the removed view's place.
    let mut effects = Effects::new();
    stage.scene.return_list(foreign, &mut effects);
    assert!(effects.released().is_empty());
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 1);
    assert_eq!(give_back(&mut stage.scene, own), [BufferId(1)]);
    assert_eq!(stage.scene.buffer_uses(BufferId(1)), 0);
}

// ----- The property test -----

#[derive(Debug, Clone)]
enum Step {
    SetBuffer {
        surface: u8,
        buffer: Option<u8>,
    },
    Hide {
        surface: u8,
        hidden: bool,
    },
    Destroy {
        surface: u8,
    },
    Create {
        surface: u8,
    },
    Latch {
        view: u8,
    },
    Return {
        pick: u8,
    },
    ReturnAll,
    /// A snapshot of the window that holds the surfaces, or its end.
    Freeze {
        snapshot: u8,
    },
    Thaw {
        snapshot: u8,
    },
    RemoveView {
        view: u8,
    },
    AddView {
        view: u8,
    },
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        5 => (any::<u8>(), proptest::option::weighted(0.85, 0u8..6))
            .prop_map(|(surface, buffer)| Step::SetBuffer { surface, buffer }),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(surface, hidden)| Step::Hide { surface, hidden }),
        1 => any::<u8>().prop_map(|surface| Step::Destroy { surface }),
        2 => any::<u8>().prop_map(|surface| Step::Create { surface }),
        5 => any::<u8>().prop_map(|view| Step::Latch { view }),
        4 => any::<u8>().prop_map(|pick| Step::Return { pick }),
        1 => Just(Step::ReturnAll),
        2 => any::<u8>().prop_map(|snapshot| Step::Freeze { snapshot }),
        2 => any::<u8>().prop_map(|snapshot| Step::Thaw { snapshot }),
        1 => any::<u8>().prop_map(|view| Step::RemoveView { view }),
        1 => any::<u8>().prop_map(|view| Step::AddView { view }),
    ]
}

const SURFACES: usize = 4;
const VIEWS: usize = 2;
const SNAPSHOTS: usize = 3;
/// The distinct buffers a client's snapshots may reference: half of the six the runs show.
const FROZEN_BUFFERS: usize = 3;

/// The plain model: which buffer each surface shows, which each snapshot froze, and the buffers
/// each list out draws, read from its entries. A buffer's uses are their count.
struct Model {
    shown: [Option<(NodeId, Option<BufferId>)>; SURFACES],
    frozen: [Option<(NodeId, Vec<BufferId>)>; SNAPSHOTS],
    out: Vec<(Vec<BufferId>, RenderList)>,
}

impl Model {
    fn uses(&self, buffer: BufferId) -> u32 {
        let by_tree = self
            .shown
            .iter()
            .filter(|shown| matches!(shown, Some((_, Some(id))) if *id == buffer))
            .count();
        let by_lists: usize = self
            .out
            .iter()
            .map(|(drawn, _)| drawn.iter().filter(|id| **id == buffer).count())
            .sum();
        let by_snapshots = self
            .frozen
            .iter()
            .flatten()
            .flat_map(|(_, held)| held)
            .filter(|id| **id == buffer)
            .count();
        (by_tree + by_snapshots + by_lists) as u32
    }

    /// The buffers the surfaces show, one for each.
    fn showing(&self) -> Vec<BufferId> {
        self.shown.iter().filter_map(|shown| (*shown)?.1).collect()
    }

    /// The distinct buffers the snapshots hold, and `more`.
    fn frozen_with(&self, more: &[BufferId]) -> usize {
        let held = self.frozen.iter().flatten().flat_map(|(_, held)| held);
        held.chain(more).collect::<HashSet<_>>().len()
    }
}

#[test]
fn each_buffer_is_released_exactly_once_as_a_counting_model_says() {
    let mut runner = TestRunner::new(Config {
        cases: common::cases(256),
        failure_persistence: None,
        ..Config::default()
    });
    runner
        .run(&proptest::collection::vec(step(), 1..80), |steps| {
            let mut stage = Stage::new();
            let root = stage.root;
            // One client owns every snapshot: a quarter of the budget is its share.
            let share = FROZEN_BUFFERS as u64 * buffer(0).map_or(0, |buffer| buffer.bytes);
            stage.scene.set_snapshot_budget(4 * share);
            let place = Rect::new(0.0, 0.0, 20.0, 4.0);
            let window = stage.group(root, place);
            let preview = stage.id();
            let batch = &mut stage.batch;
            batch.create_preview(preview, Some(root), ZOrder::Top, window);
            stage.place(preview, Rect::new(0.0, 5.0, 10.0, 2.0));
            stage.apply();
            let mut model = Model {
                shown: [None; SURFACES],
                frozen: [const { None }; SNAPSHOTS],
                out: Vec::new(),
            };
            let mut views: [Option<ViewId>; VIEWS] = [None; VIEWS];
            let mut generation = 1u64;
            let mut frame = 0u64;
            let all: Vec<BufferId> = (0..6).map(BufferId).collect();
            for step in &steps {
                let before: HashMap<BufferId, u32> =
                    all.iter().map(|id| (*id, model.uses(*id))).collect();
                let mut handed: HashSet<BufferId> = HashSet::new();
                let mut effects = Effects::new();
                match *step {
                    Step::SetBuffer { surface, buffer } => {
                        let index = usize::from(surface) % SURFACES;
                        let Some((node, _)) = model.shown[index] else {
                            continue;
                        };
                        generation += 1;
                        let id = buffer.map(|id| BufferId(u64::from(id)));
                        stage.batch.set_buffer(
                            node,
                            id.and_then(|id| self::buffer(id.0)),
                            generation,
                            &[],
                        );
                        stage.apply();
                        effects = std::mem::take(&mut stage.effects);
                        handed.extend(id);
                        model.shown[index] = Some((node, id));
                    }
                    Step::Hide { surface, hidden } => {
                        let Some((node, _)) = model.shown[usize::from(surface) % SURFACES] else {
                            continue;
                        };
                        stage
                            .batch
                            .set_opacity(node, if hidden { 0.0 } else { 1.0 });
                        stage.apply();
                        effects = std::mem::take(&mut stage.effects);
                    }
                    Step::Destroy { surface } => {
                        let index = usize::from(surface) % SURFACES;
                        let Some((node, _)) = model.shown[index].take() else {
                            continue;
                        };
                        stage.batch.destroy(node);
                        stage.apply();
                        effects = std::mem::take(&mut stage.effects);
                    }
                    Step::Create { surface } => {
                        let index = usize::from(surface) % SURFACES;
                        if model.shown[index].is_some() {
                            continue;
                        }
                        let node = stage.id();
                        stage.batch.create_surface(node, Some(window), ZOrder::Top);
                        stage.place(node, Rect::new(index as f64 * 5.0, 0.0, 4.0, 4.0));
                        stage.apply();
                        model.shown[index] = Some((node, None));
                    }
                    Step::Latch { view } => {
                        let index = usize::from(view) % VIEWS;
                        let Some(view) = views[index] else { continue };
                        frame += 1;
                        if let Ok(Latch::List(list)) =
                            stage.scene.latch(view, FrameId(frame), &mut effects)
                        {
                            let drawn: Vec<BufferId> = list
                                .entries()
                                .iter()
                                .filter_map(|entry| match entry.content {
                                    Content::Buffer { buffer, .. } => Some(buffer),
                                    Content::Fill(_) => None,
                                })
                                .collect();
                            // Every buffer drawn is one a surface shows, or a snapshot holds.
                            for id in &drawn {
                                let mut held = model.frozen.iter().flatten();
                                prop_assert!(
                                    model.showing().contains(id)
                                        || held.any(|(_, held)| held.contains(id))
                                );
                            }
                            model.out.push((drawn, list));
                        }
                    }
                    Step::Freeze { snapshot } => {
                        let index = usize::from(snapshot) % SNAPSHOTS;
                        if model.frozen[index].is_some() {
                            continue;
                        }
                        let node = stage.id();
                        let batch = &mut stage.batch;
                        batch.create_snapshot(node, Some(root), ZOrder::Top, window);
                        stage.place(node, place);
                        stage.apply();
                        effects = std::mem::take(&mut stage.effects);
                        // Past the client's share, it is inert and holds nothing.
                        let mut held = model.showing();
                        let past = model.frozen_with(&held) > FROZEN_BUFFERS;
                        prop_assert_eq!(effects.inert().len(), usize::from(past));
                        if past {
                            held.clear();
                        }
                        model.frozen[index] = Some((node, held));
                        let bytes = stage.scene.client_snapshots().bytes;
                        let expected = model.frozen_with(&[]) as u64 * share;
                        prop_assert_eq!(bytes * FROZEN_BUFFERS as u64, expected);
                    }
                    Step::Thaw { snapshot } => {
                        let index = usize::from(snapshot) % SNAPSHOTS;
                        let Some((node, _)) = model.frozen[index].take() else {
                            continue;
                        };
                        stage.batch.destroy(node);
                        stage.apply();
                        effects = std::mem::take(&mut stage.effects);
                    }
                    Step::Return { pick } => {
                        if model.out.is_empty() {
                            continue;
                        }
                        let (_, list) = model.out.remove(usize::from(pick) % model.out.len());
                        stage.scene.return_list(list, &mut effects);
                    }
                    Step::ReturnAll => {
                        let mut released = Vec::new();
                        for (_, list) in model.out.drain(..) {
                            stage.scene.return_list(list, &mut effects);
                            released.extend_from_slice(effects.released());
                        }
                        effects = Effects::new();
                        // Checked below as one call: the released of every return.
                        let after: HashMap<BufferId, u32> =
                            all.iter().map(|id| (*id, model.uses(*id))).collect();
                        let mut expected: Vec<BufferId> = all
                            .iter()
                            .copied()
                            .filter(|id| before[id] > 0 && after[id] == 0)
                            .collect();
                        released.sort();
                        expected.sort();
                        prop_assert_eq!(released, expected);
                        continue;
                    }
                    Step::RemoveView { view } => {
                        let index = usize::from(view) % VIEWS;
                        if let Some(view) = views[index].take() {
                            stage.scene.remove_view(view).expect("the view");
                        }
                    }
                    Step::AddView { view } => {
                        let index = usize::from(view) % VIEWS;
                        if views[index].is_none() {
                            let mut config = common::config(root, 20, 10, 120 + 30 * index as u16);
                            config.frames_in_flight = 2;
                            views[index] = Some(stage.scene.add_view(config).expect("a view"));
                        }
                    }
                }
                let after: HashMap<BufferId, u32> =
                    all.iter().map(|id| (*id, model.uses(*id))).collect();
                for id in &all {
                    prop_assert_eq!(
                        stage.scene.buffer_uses(*id),
                        after[id],
                        "uses of {:?} after {:?}",
                        id,
                        step
                    );
                }
                let mut expected: Vec<BufferId> = all
                    .iter()
                    .copied()
                    .filter(|id| (before[id] > 0 || handed.contains(id)) && after[id] == 0)
                    .collect();
                let mut released = effects.released().to_vec();
                released.sort();
                expected.sort();
                prop_assert_eq!(released, expected, "after {:?}", step);
            }
            // At the end, every list returned and every surface and snapshot destroyed: nothing is in use.
            for (_, list) in model.out.drain(..) {
                stage.scene.return_list(list, &mut stage.effects);
            }
            for shown in model.shown.iter_mut() {
                if let Some((node, _)) = shown.take() {
                    stage.batch.destroy(node);
                }
            }
            for (node, _) in model.frozen.iter_mut().filter_map(Option::take) {
                stage.batch.destroy(node);
            }
            stage.apply();
            for id in &all {
                prop_assert_eq!(stage.scene.buffer_uses(*id), 0);
            }
            let nothing = SnapshotLoad::default();
            prop_assert_eq!(stage.scene.client_snapshots(), nothing);
            Ok(())
        })
        .unwrap();
}
