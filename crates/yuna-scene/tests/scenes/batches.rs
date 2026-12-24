//! Nodes and batches: each kind created and each property set, a subtree destroyed, re-parenting
//! and restacking, and each reason of refusal refusing the whole batch while the lists out stay.
//! (Random batches that never panic and keep the scene's invariants are a unit test:
//! `src/tests.rs`, which reads the scene's insides.)

use yuna_scene::{
    BufferSize, Colour, Content, NewBuffer, NodeId, NodeState, Owner, Refusal, ZOrder,
};
use yuna_types::{BufferId, BufferRect, BufferSourceRect, ClientId, Point, Rect, Size, Transform};

use crate::common::{self, Stage, description, entry_of, give_back, latch, latch_unchanged};

const RED: Colour = Colour {
    red: 1.0,
    green: 0.0,
    blue: 0.0,
    alpha: 1.0,
};

#[test]
fn each_kind_is_created_and_each_property_set() {
    let mut stage = Stage::new();
    let root = stage.root;
    let (group, surface, fill) = (stage.id(), stage.id(), stage.id());
    let batch = &mut stage.batch;
    batch.create_group(group, Some(root), ZOrder::Top);
    batch.set_position(group, Point { x: 10.0, y: 20.0 });
    batch.set_size(group, Size { w: 200.0, h: 100.0 });
    batch.set_opacity(group, 1.0);
    batch.set_clip(group, Some(Rect::new(0.0, 0.0, 150.0, 100.0)));
    batch.set_snaps_corner(group, true);
    batch.set_axis(group, None);
    batch.create_surface(surface, Some(group), ZOrder::Top);
    batch.set_position(surface, Point { x: 5.0, y: 5.0 });
    batch.set_size(surface, Size { w: 40.0, h: 30.0 });
    batch.set_opacity(surface, 0.5);
    batch.set_corner_radius(surface, 4.0);
    batch.set_opaque_region(surface, &[Rect::new(0.0, 0.0, 40.0, 30.0)]);
    batch.set_description(surface, Some(&description(1)));
    batch.set_source(
        surface,
        Some(BufferSourceRect {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 15.0,
        }),
    );
    batch.set_buffer_transform(surface, Transform::Rotate180);
    batch.set_buffer(
        surface,
        Some(NewBuffer {
            id: BufferId(1),
            size: BufferSize {
                width: 40,
                height: 30,
            },
            bytes: 4800,
        }),
        1,
        &[],
    );
    batch.create_fill(fill, Some(group), ZOrder::At(0));
    batch.set_position(fill, Point { x: 100.0, y: 0.0 });
    batch.set_size(fill, Size { w: 80.0, h: 50.0 });
    batch.set_colour(fill, RED);
    batch.set_corner_radius(fill, 0.0);
    stage.apply();
    for node in [group, surface, fill] {
        assert_eq!(stage.scene.node_state(node), NodeState::Live);
    }
    assert_eq!(stage.scene.parent(surface), Some(group));
    assert_eq!(
        stage.scene.children(group).collect::<Vec<_>>(),
        [fill, surface]
    );

    let view = stage.view(400, 300, 120);
    let list = latch(&mut stage.scene, view, 1);
    let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(nodes, [fill, surface], "back to front");
    let drawn_fill = entry_of(&list, fill).expect("the fill");
    assert_eq!(drawn_fill.content, Content::Fill(RED));
    assert_eq!(
        (drawn_fill.destination.x, drawn_fill.destination.y),
        (110, 20)
    );
    assert_eq!(
        drawn_fill.visible,
        common::pixels(110, 20, 50, 50),
        "the group's clip cuts it"
    );
    assert!(
        !drawn_fill.opaque,
        "a fill hides nothing without an opaque region"
    );
    let drawn_surface = entry_of(&list, surface).expect("the surface");
    assert_eq!(drawn_surface.visible, common::pixels(15, 25, 40, 30));
    assert_eq!(drawn_surface.opacity, 0.5);
    assert_eq!(drawn_surface.corner_radius, 4.0);
    assert_eq!(drawn_surface.transform, Transform::Rotate180);
    assert!(!drawn_surface.opaque, "half transparent");
    let index = drawn_surface.description.expect("a description");
    assert_eq!(list.description(index), Some(&description(1)));
    match drawn_surface.content {
        Content::Buffer {
            buffer,
            generation,
            source,
            ..
        } => {
            assert_eq!((buffer, generation), (BufferId(1), 1));
            assert_eq!(source.w, 20.0);
        }
        Content::Fill(_) => panic!("a surface draws its buffer"),
    }
    give_back(&mut stage.scene, list);
}

#[test]
fn a_node_and_its_subtree_are_destroyed() {
    let mut stage = Stage::new();
    let root = stage.root;
    let outer = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let inner = stage.group(outer, Rect::new(0.0, 0.0, 50.0, 50.0));
    let fill = stage.fill(inner, Rect::new(0.0, 0.0, 10.0, 10.0));
    let surface = stage.surface(inner, Rect::new(0.0, 0.0, 10.0, 10.0), 7, (10, 10));
    stage.apply();
    let owner = Owner::Client(ClientId(1));
    let before = stage.scene.nodes_of(owner);
    stage.batch.destroy(outer);
    stage.apply();
    for node in [outer, inner, fill, surface] {
        assert_eq!(stage.scene.node_state(node), NodeState::Unknown);
    }
    assert_eq!(stage.scene.nodes_of(owner), before - 4);
    assert_eq!(stage.effects.released(), &[BufferId(7)]);
    assert_eq!(stage.scene.children(root).count(), 0);
}

#[test]
fn a_node_is_re_parented_and_restacked() {
    let mut stage = Stage::new();
    let root = stage.root;
    let first = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    let second = stage.group(root, Rect::new(200.0, 0.0, 100.0, 100.0));
    let a = stage.fill(first, Rect::new(0.0, 0.0, 10.0, 10.0));
    let b = stage.fill(first, Rect::new(5.0, 5.0, 10.0, 10.0));
    let c = stage.fill(first, Rect::new(10.0, 10.0, 10.0, 10.0));
    stage.apply();
    assert_eq!(stage.scene.children(first).collect::<Vec<_>>(), [a, b, c]);
    stage.batch.move_node(a, Some(first), ZOrder::Top);
    stage.apply();
    assert_eq!(stage.scene.children(first).collect::<Vec<_>>(), [b, c, a]);
    stage.batch.move_node(c, Some(first), ZOrder::At(0));
    stage.apply();
    assert_eq!(stage.scene.children(first).collect::<Vec<_>>(), [c, b, a]);
    stage.batch.move_node(b, Some(second), ZOrder::Top);
    stage.apply();
    assert_eq!(stage.scene.children(first).collect::<Vec<_>>(), [c, a]);
    assert_eq!(stage.scene.children(second).collect::<Vec<_>>(), [b]);
    assert_eq!(stage.scene.parent(b), Some(second));
    let view = stage.view(400, 200, 120);
    let list = latch(&mut stage.scene, view, 1);
    let moved = entry_of(&list, b).expect("drawn under its new parent");
    assert_eq!((moved.destination.x, moved.destination.y), (205, 5));
    give_back(&mut stage.scene, list);
}

/// A scene with a group, a fill and a surface of generation 1, a view, and a list out.
struct Refusing {
    stage: Stage,
    group: NodeId,
    fill: NodeId,
    surface: NodeId,
    view: yuna_scene::ViewId,
    out: Option<yuna_scene::RenderList>,
}

impl Refusing {
    fn new() -> Refusing {
        let mut stage = Stage::new();
        let root = stage.root;
        let group = stage.group(root, Rect::new(0.0, 0.0, 100.0, 100.0));
        let fill = stage.fill(group, Rect::new(0.0, 0.0, 10.0, 10.0));
        let surface = stage.surface(group, Rect::new(20.0, 0.0, 10.0, 10.0), 3, (10, 10));
        stage.apply();
        // Two frames in flight: with its one list out, the view still latches, and finds nothing.
        let mut config = common::config(root, 100, 100, 120);
        config.frames_in_flight = 2;
        let view = stage.scene.add_view(config).expect("a view");
        let out = Some(latch(&mut stage.scene, view, 1));
        Refusing {
            stage,
            group,
            fill,
            surface,
            view,
            out,
        }
    }

    /// Writes a valid creation and change, then `invalid`, applies, and checks that the batch was
    /// refused at index 2 with `expected`, and that nothing of it applied.
    fn refuse(&mut self, invalid: impl FnOnce(&mut Self), expected: impl FnOnce(&Self) -> Refusal) {
        let created = self.stage.id();
        let root = self.stage.root;
        self.stage
            .batch
            .create_fill(created, Some(root), ZOrder::Top);
        self.stage
            .batch
            .set_position(self.fill, Point { x: 50.0, y: 50.0 });
        invalid(self);
        let expected = expected(self);
        assert_eq!(self.stage.try_apply(), Err(expected));
        assert_eq!(expected.index(), 2);
        assert_eq!(self.stage.scene.node_state(created), NodeState::Handed);
        assert!(self.stage.effects.is_empty());
        // Nothing applied: the view has nothing new, and its list stays out.
        latch_unchanged(&mut self.stage.scene, self.view);
        assert_eq!(self.stage.scene.lists_out(self.view), Some(1));
        self.stage.batch.destroy(created);
        self.stage.apply();
    }
}

#[test]
fn each_reason_refuses_the_whole_batch_and_the_last_lists_stay() {
    let mut refusing = Refusing::new();
    let stale = refusing.stage.id();
    let handed = refusing.stage.id();
    refusing.stage.batch.destroy(stale);
    refusing.stage.apply();
    // Destroying an id not created gave it back: a later batch has nothing new for the view.
    refusing.refuse(
        |r| r.stage.batch.set_position(stale, Point::default()),
        |_| Refusal::UnknownNode {
            index: 2,
            node: stale,
        },
    );
    refusing.refuse(
        |r| r.stage.batch.set_position(handed, Point::default()),
        |_| Refusal::NotCreated {
            index: 2,
            node: handed,
        },
    );
    refusing.refuse(
        |r| r.stage.batch.create_fill(r.fill, None, ZOrder::Top),
        |r| Refusal::AlreadyCreated {
            index: 2,
            node: r.fill,
        },
    );
    refusing.refuse(
        |r| r.stage.batch.move_node(r.group, Some(r.group), ZOrder::Top),
        |r| Refusal::Cycle {
            index: 2,
            node: r.group,
        },
    );
    let orphan = refusing.stage.id();
    refusing.refuse(
        |r| r.stage.batch.create_fill(orphan, Some(r.fill), ZOrder::Top),
        |r| Refusal::NotAGroup {
            index: 2,
            node: orphan,
            named: r.fill,
        },
    );
    refusing.refuse(
        |r| {
            r.stage
                .batch
                .set_buffer_transform(r.fill, Transform::Rotate90)
        },
        |r| Refusal::WrongKind {
            index: 2,
            node: r.fill,
        },
    );
    refusing.refuse(
        |r| {
            r.stage.batch.set_size(
                r.fill,
                Size {
                    w: f64::NAN,
                    h: 1.0,
                },
            )
        },
        |r| Refusal::InvalidValue {
            index: 2,
            node: r.fill,
        },
    );
    refusing.refuse(
        |r| r.stage.batch.damage_surface(r.surface, 1, &[]),
        |r| Refusal::StaleGeneration {
            index: 2,
            node: r.surface,
        },
    );
    // The list out comes back and releases nothing: the surface still shows its buffer.
    let list = refusing.out.take().expect("the list out");
    assert!(give_back(&mut refusing.stage.scene, list).is_empty());
}

#[test]
fn a_stale_id_is_refused() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    stage.batch.destroy(fill);
    stage.apply();
    // Its slot handed out again names another node; the old id stays stale.
    let reused = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    assert_ne!(reused, fill);
    stage.batch.set_opacity(fill, 0.5);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::UnknownNode {
            index: 0,
            node: fill
        })
    );
    // Destroyed earlier in the same batch, with its parent: stale too.
    let group = stage.group(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    let child = stage.fill(group, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    stage.batch.destroy(group);
    stage.batch.set_opacity(child, 0.5);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::UnknownNode {
            index: 1,
            node: child
        })
    );
    assert_eq!(stage.scene.node_state(child), NodeState::Live);
}

#[test]
fn a_cycle_is_refused() {
    let mut stage = Stage::new();
    let root = stage.root;
    let top = stage.group(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    let middle = stage.group(top, Rect::new(0.0, 0.0, 10.0, 10.0));
    let bottom = stage.group(middle, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    stage.batch.move_node(top, Some(bottom), ZOrder::Top);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::Cycle {
            index: 0,
            node: top
        })
    );
    // A cycle made by two moves of one batch.
    let side = stage.group(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    stage.apply();
    stage.batch.move_node(side, Some(bottom), ZOrder::Top);
    stage.batch.move_node(top, Some(side), ZOrder::Top);
    assert_eq!(
        stage.try_apply(),
        Err(Refusal::Cycle {
            index: 1,
            node: top
        })
    );
    assert_eq!(stage.scene.parent(side), Some(root));
}

/// An operation that writes one value into a batch.
type WriteValue = Box<dyn Fn(&mut yuna_scene::Batch, NodeId)>;

#[test]
fn bad_values_are_refused() {
    let mut stage = Stage::new();
    let root = stage.root;
    let fill = stage.fill(root, Rect::new(0.0, 0.0, 10.0, 10.0));
    let surface = stage.surface(root, Rect::new(0.0, 0.0, 10.0, 10.0), 1, (10, 10));
    stage.apply();
    let rect = |w: f64| Rect::new(0.0, 0.0, w, 1.0);
    let writes: Vec<(NodeId, WriteValue)> = vec![
        (
            fill,
            Box::new(|b, n| {
                b.set_position(
                    n,
                    Point {
                        x: f64::NAN,
                        y: 0.0,
                    },
                )
            }),
        ),
        (
            fill,
            Box::new(|b, n| {
                b.set_position(
                    n,
                    Point {
                        x: 0.0,
                        y: f64::INFINITY,
                    },
                )
            }),
        ),
        (
            fill,
            Box::new(|b, n| b.set_size(n, Size { w: -1.0, h: 1.0 })),
        ),
        (
            fill,
            Box::new(|b, n| {
                b.set_size(
                    n,
                    Size {
                        w: 1.0,
                        h: f64::INFINITY,
                    },
                )
            }),
        ),
        (fill, Box::new(|b, n| b.set_opacity(n, -0.1))),
        (fill, Box::new(|b, n| b.set_opacity(n, 1.1))),
        (fill, Box::new(|b, n| b.set_opacity(n, f32::NAN))),
        (fill, Box::new(|b, n| b.set_corner_radius(n, -1.0))),
        (fill, Box::new(|b, n| b.set_corner_radius(n, f64::NAN))),
        (fill, Box::new(move |b, n| b.set_clip(n, Some(rect(-2.0))))),
        (
            fill,
            Box::new(move |b, n| b.set_clip(n, Some(rect(f64::NAN)))),
        ),
        (
            fill,
            Box::new(move |b, n| b.set_opaque_region(n, &[rect(1.0), rect(-1.0)])),
        ),
        (
            fill,
            Box::new(|b, n| b.set_colour(n, Colour { alpha: 1.5, ..RED })),
        ),
        (
            fill,
            Box::new(|b, n| {
                b.set_colour(
                    n,
                    Colour {
                        red: f32::NAN,
                        ..RED
                    },
                )
            }),
        ),
        (
            surface,
            Box::new(|b, n| {
                b.set_source(
                    n,
                    Some(BufferSourceRect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 1.0,
                    }),
                )
            }),
        ),
        (
            surface,
            Box::new(|b, n| {
                b.set_source(
                    n,
                    Some(BufferSourceRect {
                        x: -1.0,
                        y: 0.0,
                        w: 1.0,
                        h: 1.0,
                    }),
                )
            }),
        ),
        (
            surface,
            Box::new(|b, n| {
                b.set_buffer(
                    n,
                    Some(NewBuffer {
                        id: BufferId(2),
                        size: BufferSize {
                            width: 0,
                            height: 5,
                        },
                        bytes: 0,
                    }),
                    9,
                    &[BufferRect::default()],
                )
            }),
        ),
    ];
    for (number, (node, write)) in writes.iter().enumerate() {
        write(&mut stage.batch, *node);
        assert_eq!(
            stage.try_apply(),
            Err(Refusal::InvalidValue {
                index: 0,
                node: *node
            }),
            "value {number}"
        );
    }
}
