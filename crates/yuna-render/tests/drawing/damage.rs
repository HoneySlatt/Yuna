//! The pixel test (ADR-0133): over random sequences of changes to random scenes, at scales 1, 1.25
//! and 1.5, a frame drawn from the ones before with the damage the scene found equals the same
//! frame drawn whole, bit for bit, and both are what the list says within the filters' fractions.

use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::{FileFailurePersistence, RngSeed};
use yuna_colour::steps::{AffineFilter, BlendFormat, ChannelGains, FinalSteps, Gain};
use yuna_render::RenderError;
use yuna_scene::{Colour, NodeId, Owner, Placement, ZOrder};
use yuna_types::{BufferRect, BufferSourceRect, Point, Rect, Transform};

use crate::common::{Buffer, Stage, all, assert_valid, draw, noise, noise_pixel, renderer};

const VIEW: (u32, u32) = (96, 72);
/// The most nodes of a scene, its root aside.
const NODES: usize = 14;

/// One change: which, to which node, and the numbers it takes, each from 0 to 1.
#[derive(Debug, Clone)]
struct Change {
    kind: u8,
    node: Index,
    seed: u32,
    numbers: [f64; 4],
}

fn change() -> impl Strategy<Value = Change> {
    let numbers = [0.0..1.0f64, 0.0..1.0f64, 0.0..1.0f64, 0.0..1.0f64];
    (0..32u8, any::<Index>(), any::<u32>(), numbers).prop_map(|(kind, node, seed, numbers)| {
        Change {
            kind,
            node,
            seed,
            numbers,
        }
    })
}

/// A node, and for a surface the last content its client committed.
struct Node {
    id: NodeId,
    parent: NodeId,
    size: (f64, f64),
    group: bool,
    /// A surface's.
    content: Option<Content>,
}

struct Content {
    buffer: Buffer,
    name: u64,
    /// The part whose pixels are opaque.
    opaque: BufferRect,
}

struct World {
    stage: Stage,
    nodes: Vec<Node>,
    /// The next buffer's name.
    names: u64,
}

/// A place in eighths of a unit, at times past the view's edges.
fn place([x, y, w, h]: [f64; 4]) -> Rect {
    let eighths = |value: f64, most: f64| (value * most * 8.0).floor() / 8.0;
    Rect::new(
        eighths(x, 100.0) - 12.0,
        eighths(y, 76.0) - 12.0,
        eighths(w, 60.0) + 0.5,
        eighths(h, 50.0) + 0.5,
    )
}

/// A part of a buffer of `size`, of a pixel at least.
fn part(size: (u32, u32), [x, y, w, h]: [f64; 4]) -> BufferRect {
    let cut = |start: f64, length: f64, side: u32| {
        let at = (start * f64::from(side)) as u32;
        (at, 1 + (length * f64::from(side - at - 1)) as u32)
    };
    let ((x, width), (y, height)) = (cut(x, w, size.0), cut(y, h, size.1));
    BufferRect {
        x,
        y,
        width,
        height,
    }
}

impl World {
    /// Writes `change` to the batch.
    fn write(&mut self, change: &Change) {
        let numbers = change.numbers;
        let [first, second, ..] = numbers;
        if change.kind < 6 || change.kind >= 30 || self.nodes.is_empty() {
            if self.nodes.len() < NODES {
                self.create(change);
            }
            return;
        }
        let mut at = change.node.index(self.nodes.len());
        if matches!(change.kind, 26..30) {
            // A group's opacity and corners, more often than any other's.
            let groups = (0..self.nodes.len()).filter(|&at| self.nodes[at].group);
            let groups: Vec<usize> = groups.collect();
            if groups.is_empty() {
                return;
            }
            at = *change.node.get(&groups);
        }
        let node = &mut self.nodes[at];
        let id = node.id;
        let batch = &mut self.stage.batch;
        match change.kind {
            6 | 7 => {
                let place = place(numbers);
                batch.set_position(
                    id,
                    Point {
                        x: place.x,
                        y: place.y,
                    },
                );
            }
            8 => {
                node.size = (place(numbers).w, place(numbers).h);
                batch.set_size(id, place(numbers).size());
            }
            9 | 26 | 27 => batch.set_opacity(id, if first < 0.4 { 1.0 } else { second as f32 }),
            10 | 28 | 29 => {
                let radius = if first < 0.3 { 0.0 } else { second * 14.0 };
                batch.set_corner_radius(id, radius);
            }
            11 => {
                let inside = Rect::new(first * 9.0, second * 9.0, node.size.0, node.size.1);
                batch.set_clip(id, (first < 0.7).then_some(inside));
            }
            12 => {
                let order = if first < 0.5 {
                    ZOrder::Top
                } else {
                    ZOrder::At((second * 6.0) as usize)
                };
                batch.move_node(id, Some(node.parent), order);
            }
            13 => {
                batch.destroy(id);
                // And all it holds: a node comes after its parent.
                let mut gone = vec![id];
                self.nodes.retain(|node| {
                    let goes = node.id == id || gone.contains(&node.parent);
                    if goes {
                        gone.push(node.id);
                    }
                    !goes
                });
            }
            14 => {
                let placement = match change.seed % 3 {
                    0 => Placement::Edges,
                    1 => Placement::Root,
                    _ => Placement::X11,
                };
                if node.content.is_some() {
                    batch.set_placement(id, placement);
                }
            }
            // What a client says is opaque, true or not: what it says is what is drawn.
            15 => {
                let (width, height) = node.size;
                let said = Rect::new(
                    first * width,
                    second * height,
                    numbers[2] * width,
                    numbers[3] * height,
                );
                if node.content.is_some() {
                    batch.set_opaque_region(id, &[said]);
                }
            }
            16 => {
                if node.content.is_some() {
                    let transform = Transform::ALL[change.seed as usize % Transform::ALL.len()];
                    batch.set_buffer_transform(id, transform);
                }
            }
            17 => {
                if let Some(content) = &node.content {
                    let size = (content.buffer.width, content.buffer.height);
                    let part = part(size, numbers);
                    let source = BufferSourceRect {
                        x: f64::from(part.x) + first * 0.5,
                        y: f64::from(part.y),
                        w: f64::from(part.width) - first * 0.5,
                        h: f64::from(part.height),
                    };
                    batch.set_source(id, (second < 0.7).then_some(source));
                }
            }
            _ => self.commit(at, change),
        }
    }

    /// A client's commit: a part of its content changed, in its buffer or in another.
    fn commit(&mut self, at: usize, change: &Change) {
        let node = &mut self.nodes[at];
        let Some(content) = &mut node.content else {
            return;
        };
        let (width, height) = (content.buffer.width, content.buffer.height);
        let changed = part((width, height), change.numbers);
        for y in changed.y..changed.y + changed.height {
            for x in changed.x..changed.x + changed.width {
                content.buffer.pixels[(y * width + x) as usize] =
                    noise_pixel(change.seed, content.opaque, x, y);
            }
        }
        // One in two goes on in the other of a pair of buffers.
        if change.seed.is_multiple_of(2) {
            content.name ^= 1;
        }
        let (id, name, buffer) = (node.id, content.name, content.buffer.clone());
        self.stage.attach(id, name, buffer, &[changed]);
    }

    fn create(&mut self, change: &Change) {
        let mut place = place(change.numbers);
        let [first, second, third, fourth] = change.numbers;
        let groups: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|node| node.group)
            .map(|node| node.id)
            .collect();
        let fill = matches!(change.kind, 0 | 1);
        let group = change.kind == 2 || change.kind >= 30;
        // In a group rather than not, and then over some of what it holds.
        let parent = match change.seed as usize % (2 * groups.len() + 1) {
            at if at < 2 * groups.len() => {
                place.x = (place.x / 32.0).floor() * 4.0;
                place.y = (place.y / 32.0).floor() * 4.0;
                groups[at / 2]
            }
            _ => self.stage.root,
        };
        let id = self.stage.scene.new_node_id(Owner::Yuna);
        let mut content = None;
        let top = ZOrder::Top;
        if group {
            self.stage.batch.create_group(id, Some(parent), top);
            self.stage
                .batch
                .set_snaps_corner(id, change.seed.is_multiple_of(2));
            if change.seed.is_multiple_of(3) {
                self.stage.batch.set_opacity(id, 0.2 + 0.7 * second as f32);
            }
            if change.seed.is_multiple_of(5) {
                self.stage.batch.set_corner_radius(id, third * 14.0);
            }
            self.stage.place(id, place);
        } else if fill {
            self.stage.batch.create_fill(id, Some(parent), top);
            self.stage.place(id, place);
            let alpha = if change.kind == 0 { 1.0 } else { third as f32 };
            self.stage.batch.set_colour(
                id,
                Colour {
                    red: first as f32,
                    green: second as f32,
                    blue: fourth as f32,
                    alpha,
                },
            );
            if change.kind == 0 {
                let whole = Rect::new(0.0, 0.0, place.w, place.h);
                self.stage.batch.set_opaque_region(id, &[whole]);
            }
        } else {
            self.stage.batch.create_surface(id, Some(parent), top);
            self.stage.place(id, place);
            // From a third of its place to twice it, or its own size in pixels.
            let scale = f64::from(self.stage.config.scale.in_120ths()) / 120.0;
            let by = if change.seed.is_multiple_of(3) {
                scale
            } else {
                0.3 + 1.8 * fourth
            };
            let side = |length: f64| ((length * by).round() as u32).max(1);
            let size = (side(place.w), side(place.h));
            let opaque = if change.kind == 3 {
                all(size)
            } else {
                part(size, [first * 0.5, second * 0.5, 0.8, 0.8])
            };
            // What the client says is opaque, all its opaque texels, at their place in its surface.
            let unit = (place.w / f64::from(size.0), place.h / f64::from(size.1));
            let said = Rect::new(
                f64::from(opaque.x) * unit.0,
                f64::from(opaque.y) * unit.1,
                f64::from(opaque.width) * unit.0,
                f64::from(opaque.height) * unit.1,
            );
            self.stage.batch.set_opaque_region(id, &[said]);
            self.names += 2;
            let buffer = noise(size, change.seed, opaque);
            self.stage.attach(id, self.names, buffer.clone(), &[]);
            content = Some(Content {
                buffer,
                name: self.names,
                opaque,
            });
        }
        self.nodes.push(Node {
            id,
            parent,
            size: (place.w, place.h),
            group,
            content,
        });
    }
}

/// The final steps of a view, by number: none, half the time.
fn steps(number: u8) -> FinalSteps {
    let mut steps = FinalSteps::NONE;
    if number & 1 != 0 && number & 8 != 0 {
        steps.night_light = ChannelGains::new([1.0, 0.8, 0.55]);
    }
    if number & 2 != 0 && number & 8 != 0 {
        steps.filter = Some(AffineFilter::INVERSION);
    }
    if number & 4 != 0 && number & 8 != 0 {
        steps.dimming = Gain::new(0.7);
    }
    steps
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: from_environment("PROPTEST_CASES", 96),
        rng_seed: RngSeed::Fixed(from_environment("PROPTEST_RNG_SEED", 1)),
        max_shrink_iters: 2_000,
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        ))),
        ..ProptestConfig::default()
    })]

    #[test]
    fn a_frame_drawn_from_its_damage_equals_the_frame_drawn_whole(
        scale in prop::sample::select(vec![120u16, 150, 180]),
        transform in prop::sample::select(Transform::ALL.to_vec()),
        deep in any::<bool>(),
        images in 1..4usize,
        frames in prop::collection::vec((prop::collection::vec(change(), 1..5), 0..16u8), 1..16),
    ) {
        let format = if deep { BlendFormat::Unorm10 } else { BlendFormat::Unorm8 };
        let mut renderer = renderer(&[BlendFormat::Unorm8, BlendFormat::Unorm10]);
        // The output keeps 8 bits: a view blended in 10 goes through the last pass.
        let output = if images == 2 { BlendFormat::Unorm8 } else { format };
        let mut damaged = renderer.canvas(VIEW, output, images).expect("a canvas");
        let mut whole = renderer.canvas(VIEW, output, 1).expect("a canvas");
        let mut plain = renderer.canvas(VIEW, format, 1).expect("a canvas");
        // Its canvases are not the others': what is given to it is refused.
        let mut refusing = crate::common::renderer(&[format]);
        let mut world = World {
            stage: Stage::with(VIEW, scale, transform, format),
            nodes: Vec::new(),
            names: 0,
        };
        for (changes, number) in &frames {
            for change in changes {
                world.write(change);
            }
            // The steps change now and then.
            if number % 5 == 0 {
                world.stage.configure(|config| config.steps = steps(*number));
            }
            let Some(list) = world.stage.latch() else {
                continue;
            };
            for group in list.groups() {
                let seen = if group.apart { &APART } else { &FLAT };
                seen.fetch_add(1, Ordering::Relaxed);
            }
            let buffers = &mut world.stage.buffers;
            // A frame lost now and then: the next is drawn from an image two lists old or more.
            if number % 4 == 1 {
                let refused = refusing.draw(&list, &mut damaged, buffers);
                prop_assert_eq!(refused, Err(RenderError::Foreign));
                world.stage.give_back(list);
                continue;
            }
            let (_, from_damage) = draw(&mut renderer, &mut damaged, &list, buffers);
            whole.invalidate();
            let (_, at_once) = draw(&mut renderer, &mut whole, &list, buffers);
            let differs = from_damage.differs(&at_once);
            prop_assert!(differs.is_none(), "{} {list:#?}", differs.unwrap_or_default());
            if *list.steps() == FinalSteps::NONE && output == format {
                plain.invalidate();
                let (_, plain) = draw(&mut renderer, &mut plain, &list, buffers);
                let departs = plain.departs_from(&list, buffers);
                prop_assert!(departs.is_none(), "{} {list:#?}", departs.unwrap_or_default());
            }
            world.stage.give_back(list);
        }
        assert_valid();
        // How often the runs reach what they are for.
        let seen = [&FLAT, &APART].map(|seen| seen.load(Ordering::Relaxed));
        eprintln!("groups drawn flat and apart: {seen:?}");
    }
}

/// The groups faded or rounded the lists named, drawn flat and apart.
static FLAT: AtomicUsize = AtomicUsize::new(0);
static APART: AtomicUsize = AtomicUsize::new(0);

/// The number the variable `name` holds, or `default`: the same cases at each run, unless asked for
/// more or for others.
fn from_environment<T: FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}
