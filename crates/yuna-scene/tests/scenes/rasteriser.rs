//! The property test against a reference rasteriser (ADR-0133, ADR-0188): over random sequences
//! of batches at scales 1, 1.25 and 1.5, under each of the eight output transforms, the image a
//! list draws over an older image, inside the damage the list gives for that image's age, equals
//! the list drawn whole, for every age the view keeps. When a latch finds nothing changed, a new
//! view of the same scene draws exactly the last image.
//!
//! The runs vary what the scene meets: a small view, or a larger one (160 by 90) whose many
//! entries pass the 32 rectangles of an age's damage and the 64 of the hidden region; one frame in
//! flight, or two, with two lists out at once and returned in either order; colour descriptions;
//! fills that are not wholly opaque; surfaces placed as windows' root surfaces, whose siblings
//! then move with them, and as X11 windows'; and, near the bounds, a chain of groups down to the
//! depth bound and a table of descriptions one short of full, so that nodes become inert and the
//! operations go on acting on them.
//!
//! The rasteriser (`common::pixel`) is plain: each pixel composited from black through every
//! entry, back to front, inside its visible region and rounded corners, blended by its opacity,
//! its colours scaled by its description; a buffer sampled at the pixel's centre. A surface's
//! content is a grid of the generations that last changed each of its pixels, so that a commit
//! changes exactly what its damage says, as Wayland's damage promises; its colour comes from that
//! generation. Every surface's content is opaque, and a fill not wholly opaque is given no opaque
//! region, as the core does: an opaque region tells the truth wherever it is set.
//!
//! The runs also mark nodes never captured and cursors, and lock and unlock the scene, a group of
//! Yuna's own marked shown while locked under the root. A second view, a capture of the first,
//! blanks the nodes never captured and leaves the cursors out; its lists are checked as the first
//! view's are, and, when a list names the first view's frame to copy, its image is that frame's.
//!
//! And they create snapshots and previews of groups, at the group's place and size or elsewhere and
//! stretched, which later operations move, mark, size and destroy as any node, while the groups
//! they draw go on changing or go. A snapshot's content is the group's when it was made. At a
//! run's end, a snapshot and a preview of some groups, each put at its group's own place, draw
//! exactly the entries the group draws.
//!
//! The test prints how often the runs reached each of these.

use std::cell::RefCell;
use std::collections::HashMap;

use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use yuna_scene::{
    Axis, Batch, BufferSize, Colour, Content, DAMAGE_RECTS, DESCRIPTIONS, Damage, Effects, Filter,
    GROUP_DEPTH, Latch, NewBuffer, NodeId, Owner, Placement, RenderList, Scene, SceneId, Through,
    ViewConfig, ViewId, ZOrder,
};
use yuna_types::{
    BufferId, BufferRect, BufferSourceRect, ClientId, FrameId, Point, Rect, Size, Transform,
};

use crate::common::{self, Content2d, Contents, Image};

/// An operation as drawn: numbers the interpreter turns into a valid operation on what exists.
#[derive(Debug, Clone)]
enum Raw {
    Group {
        parent: u8,
        z: u8,
        snaps: bool,
    },
    Surface {
        parent: u8,
        z: u8,
    },
    Fill {
        parent: u8,
        z: u8,
        colour: u8,
    },
    Destroy {
        pick: u8,
    },
    Move {
        pick: u8,
        parent: u8,
        z: u8,
    },
    Position {
        pick: u8,
        x: i16,
        y: i16,
    },
    Size {
        pick: u8,
        w: u8,
        h: u8,
    },
    Opacity {
        pick: u8,
        level: u8,
    },
    Opaque {
        pick: u8,
        shape: u8,
    },
    Radius {
        pick: u8,
        radius: u8,
    },
    Clip {
        pick: u8,
        clip: Option<(u8, u8, u8, u8)>,
    },
    Buffer {
        pick: u8,
        size: u8,
        none: bool,
        damage: Vec<(u8, u8, u8, u8)>,
    },
    Damage {
        pick: u8,
        damage: Vec<(u8, u8, u8, u8)>,
    },
    Source {
        pick: u8,
        source: Option<(u8, u8, u8, u8)>,
    },
    BufferTransform {
        pick: u8,
        transform: u8,
    },
    /// A surface placed by its edges, as a window's root surface, or as an X11 window's.
    Placement {
        pick: u8,
        which: u8,
    },
    Axis {
        pick: u8,
        axis: u8,
    },
    Snaps {
        pick: u8,
        snaps: bool,
    },
    Colour {
        pick: u8,
        colour: u8,
    },
    Description {
        pick: u8,
        which: Option<u8>,
    },
    /// Fills side by side across the view, under the root: many entries, many opaque pieces.
    Tiles {
        count: u8,
        shape: u8,
        colour: u8,
        radius: u8,
    },
    /// An ordered strip of more children than one chunk holds (128), under the root: thin fills
    /// along its axis, some overlapping, which later batches move along it.
    Strip {
        count: u8,
        colour: u8,
        vertical: bool,
    },
    /// A node marked never captured, with all it holds, or no longer.
    NeverCaptured {
        pick: u8,
        never: bool,
    },
    /// A node marked a cursor, with all it holds, or no longer.
    Cursor {
        pick: u8,
        cursor: bool,
    },
    /// A snapshot or a preview of a group: beside it, at its size, or under another group and
    /// stretched.
    Freeze {
        window: u8,
        preview: bool,
        elsewhere: Option<(u8, u8, u8)>,
        z: u8,
    },
    /// The scene locked, or unlocked.
    Lock {
        locked: bool,
    },
}

fn rect4() -> impl Strategy<Value = (u8, u8, u8, u8)> {
    (any::<u8>(), any::<u8>(), any::<u8>(), any::<u8>())
}

fn raw() -> impl Strategy<Value = Raw> {
    prop_oneof![
        3 => (any::<u8>(), any::<u8>(), any::<bool>())
            .prop_map(|(parent, z, snaps)| Raw::Group { parent, z, snaps }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(parent, z)| Raw::Surface { parent, z }),
        2 => (any::<u8>(), any::<u8>(), any::<u8>())
            .prop_map(|(parent, z, colour)| Raw::Fill { parent, z, colour }),
        1 => any::<u8>().prop_map(|pick| Raw::Destroy { pick }),
        3 => (any::<u8>(), any::<u8>(), any::<u8>())
            .prop_map(|(pick, parent, z)| Raw::Move { pick, parent, z }),
        5 => (any::<u8>(), -96i16..320, -96i16..256)
            .prop_map(|(pick, x, y)| Raw::Position { pick, x, y }),
        4 => (any::<u8>(), 0u8..=96, 0u8..=96).prop_map(|(pick, w, h)| Raw::Size { pick, w, h }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(pick, level)| Raw::Opacity { pick, level }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(pick, shape)| Raw::Opaque { pick, shape }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(pick, radius)| Raw::Radius { pick, radius }),
        1 => (any::<u8>(), proptest::option::of(rect4()))
            .prop_map(|(pick, clip)| Raw::Clip { pick, clip }),
        5 => (any::<u8>(), any::<u8>(), proptest::bool::weighted(0.15),
              proptest::collection::vec(rect4(), 0..3))
            .prop_map(|(pick, size, none, damage)| Raw::Buffer { pick, size, none, damage }),
        4 => (any::<u8>(), proptest::collection::vec(rect4(), 0..3))
            .prop_map(|(pick, damage)| Raw::Damage { pick, damage }),
        1 => (any::<u8>(), proptest::option::of(rect4()))
            .prop_map(|(pick, source)| Raw::Source { pick, source }),
        1 => (any::<u8>(), any::<u8>())
            .prop_map(|(pick, transform)| Raw::BufferTransform { pick, transform }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(pick, which)| Raw::Placement { pick, which }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(pick, axis)| Raw::Axis { pick, axis }),
        1 => (any::<u8>(), any::<bool>()).prop_map(|(pick, snaps)| Raw::Snaps { pick, snaps }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(pick, colour)| Raw::Colour { pick, colour }),
        2 => (any::<u8>(), proptest::option::weighted(0.8, any::<u8>()))
            .prop_map(|(pick, which)| Raw::Description { pick, which }),
        2 => (any::<u8>(), any::<u8>(), any::<u8>(), any::<u8>())
            .prop_map(|(count, shape, colour, radius)| Raw::Tiles { count, shape, colour, radius }),
        1 => (any::<u8>(), any::<u8>(), any::<bool>())
            .prop_map(|(count, colour, vertical)| Raw::Strip { count, colour, vertical }),
        2 => (any::<u8>(), any::<bool>())
            .prop_map(|(pick, never)| Raw::NeverCaptured { pick, never }),
        2 => (any::<u8>(), any::<bool>()).prop_map(|(pick, cursor)| Raw::Cursor { pick, cursor }),
        3 => (any::<u8>(), any::<bool>(),
              proptest::option::of((any::<u8>(), 0u8..=96, 0u8..=96)), any::<u8>())
            .prop_map(|(window, preview, elsewhere, z)| {
                Raw::Freeze { window, preview, elsewhere, z }
            }),
        2 => any::<bool>().prop_map(|locked| Raw::Lock { locked }),
    ]
}

/// A run's setting: the view's scale, transform, origin, size and frames in flight, and where the
/// scene starts.
#[derive(Debug, Clone)]
struct Setting {
    scale: u16,
    transform: u8,
    origin: (i8, i8),
    /// 160 by 90 pixels rather than 28 by 20.
    large: bool,
    frames_in_flight: u8,
    near_the_bounds: bool,
}

fn setting() -> impl Strategy<Value = Setting> {
    (
        prop_oneof![Just(120u16), Just(150), Just(180)],
        0u8..8,
        (any::<i8>(), any::<i8>()),
        proptest::bool::weighted(0.25),
        1u8..=2,
        proptest::bool::weighted(0.5),
    )
        .prop_map(
            |(scale, transform, origin, large, frames_in_flight, near_the_bounds)| Setting {
                scale,
                transform,
                origin,
                large,
                frames_in_flight,
                near_the_bounds,
            },
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindOf {
    Group,
    Surface,
    Fill,
    /// Of this group.
    Snapshot(NodeId),
    /// Of this group.
    Preview(NodeId),
}

/// Whether an operation meant for some kinds of node acts on a node of `kind`.
type Kinds = fn(KindOf) -> bool;

const EVERY: Kinds = |_| true;
const GROUPS: Kinds = |kind| kind == KindOf::Group;
const SURFACES: Kinds = |kind| kind == KindOf::Surface;
const FILLS: Kinds = |kind| kind == KindOf::Fill;
/// What draws something of its own.
const DRAWING: Kinds = |kind| matches!(kind, KindOf::Surface | KindOf::Fill);
const ROUNDED: Kinds = |kind| matches!(kind, KindOf::Surface | KindOf::Fill | KindOf::Group);

#[derive(Debug, Clone)]
struct ModelNode {
    id: NodeId,
    kind: KindOf,
    parent: Option<NodeId>,
    position: Point,
    size: (f64, f64),
    /// Whether a group snaps its corner.
    snaps: bool,
    /// A fill whose colour is not wholly opaque: the core gives it no opaque region.
    translucent: bool,
}

/// The test's side: the scene, what it holds, and each surface's content.
struct Run {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    view: ViewId,
    config: ViewConfig,
    nodes: Vec<ModelNode>,
    contents: Contents,
    buffers: HashMap<NodeId, (u32, u32)>,
    sources: HashMap<NodeId, BufferSourceRect>,
    generations: HashMap<NodeId, u64>,
    keys: HashMap<NodeId, u64>,
    next_key: u64,
    next_buffer: u64,
    /// The images of the last lists, oldest first, whole.
    images: Vec<Image>,
    frame: u64,
    /// The lists out: at most one between two latches, with two frames in flight.
    out: Vec<RenderList>,
    /// What positions and sizes are multiplied by, so that they cover the view.
    spread: f64,
    reach: Reach,
    /// The capture of the first view: its own filter, the first view's mapping, and the first
    /// view to copy.
    capture: ViewId,
    capture_config: ViewConfig,
    /// The images of the capture's last lists, oldest first, whole.
    capture_images: Vec<Image>,
    /// The capture's lists out.
    capture_out: Vec<RenderList>,
    /// The frame of the first view's last list.
    view_frame: u64,
}

/// How often the runs reached what they are for, summed over them.
#[derive(Debug, Default)]
struct Reach {
    runs: usize,
    large: usize,
    two_in_flight: usize,
    near_the_bounds: usize,
    lists_checked: usize,
    /// A list returned while a newer one stays out.
    returned_out_of_order: usize,
    /// An age's damage at its bound, 32 rectangles: past it, the scene merges.
    ages_at_their_bound: usize,
    entries_with_a_description: usize,
    translucent_fills_drawn: usize,
    /// Groups the first view named faded or rounded, to be drawn apart or not.
    groups_apart: usize,
    groups_flat: usize,
    made_inert: usize,
    tiles: usize,
    /// Children of ordered strips past one chunk of 128.
    strip_children: usize,
    /// The capture's lists checked.
    capture_lists_checked: usize,
    /// Blanks the capture drew, in place of nodes never captured.
    blanks_drawn: usize,
    /// Lists of either view latched while the scene was locked.
    locked_lists: usize,
    /// Entries those lists drew: what the lock shows.
    entries_drawn_locked: usize,
    snapshots: usize,
    previews: usize,
    /// Entries the first view drew through a snapshot, and through a preview.
    entries_through_snapshots: usize,
    entries_through_previews: usize,
    /// Snapshots and previews compared with their group at its place, and the entries compared.
    twins_checked: usize,
    twins_entries: usize,
    /// The capture's lists that named the first view's frame, whose images were compared.
    copies_checked: usize,
}

impl Reach {
    fn add(&mut self, other: &Reach) {
        self.runs += other.runs;
        self.large += other.large;
        self.two_in_flight += other.two_in_flight;
        self.near_the_bounds += other.near_the_bounds;
        self.lists_checked += other.lists_checked;
        self.returned_out_of_order += other.returned_out_of_order;
        self.ages_at_their_bound += other.ages_at_their_bound;
        self.entries_with_a_description += other.entries_with_a_description;
        self.translucent_fills_drawn += other.translucent_fills_drawn;
        self.groups_apart += other.groups_apart;
        self.groups_flat += other.groups_flat;
        self.made_inert += other.made_inert;
        self.tiles += other.tiles;
        self.strip_children += other.strip_children;
        self.capture_lists_checked += other.capture_lists_checked;
        self.blanks_drawn += other.blanks_drawn;
        self.locked_lists += other.locked_lists;
        self.entries_drawn_locked += other.entries_drawn_locked;
        self.snapshots += other.snapshots;
        self.previews += other.previews;
        self.entries_through_snapshots += other.entries_through_snapshots;
        self.entries_through_previews += other.entries_through_previews;
        self.twins_checked += other.twins_checked;
        self.twins_entries += other.twins_entries;
        self.copies_checked += other.copies_checked;
    }
}

const SMALL: (u32, u32) = (28, 20);
const LARGE: (u32, u32) = (160, 90);
const SIZES: [(u32, u32); 4] = [(8, 6), (16, 12), (5, 7), (12, 12)];
/// The fills' colours: three opaque, two not; none is black, a blank's.
const PALETTE: [Colour; 5] = [
    Colour {
        red: 0.9,
        green: 0.2,
        blue: 0.1,
        alpha: 1.0,
    },
    Colour {
        red: 0.1,
        green: 0.8,
        blue: 0.3,
        alpha: 1.0,
    },
    Colour {
        red: 0.2,
        green: 0.3,
        blue: 0.9,
        alpha: 1.0,
    },
    Colour {
        red: 0.7,
        green: 0.7,
        blue: 0.1,
        alpha: 0.5,
    },
    Colour {
        red: 0.1,
        green: 0.6,
        blue: 0.9,
        alpha: 0.25,
    },
];

/// The colour descriptions a run sets: four, each scaling colours its own way.
fn description(which: u8) -> yuna_colour::description::Description {
    common::description(200 + 200 * u32::from(which % 4))
}

impl Run {
    fn new(setting: &Setting) -> Run {
        let mut scene = Scene::new(SceneId(1));
        // The runs never reach the bounds on the snapshots' bytes: `snapshots` tests them.
        scene.set_snapshot_budget(u64::MAX);
        let mut batch = Batch::new();
        let mut effects = Effects::new();
        let root = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, Size { w: 400.0, h: 400.0 });
        batch.set_position(root, Point { x: -8.0, y: -8.0 });
        let mut nodes = vec![ModelNode {
            id: root,
            kind: KindOf::Group,
            parent: None,
            position: Point::default(),
            size: (400.0, 400.0),
            snaps: false,
            translucent: false,
        }];
        if setting.near_the_bounds {
            // A chain of groups the root's size, its last two levels short of the depth bound: a
            // child of it is drawn, a great-grandchild inert. Only the last is the run's to use.
            let mut parent = root;
            for _ in 0..GROUP_DEPTH - 2 {
                let group = scene.new_node_id(Owner::Yuna);
                batch.create_group(group, Some(parent), ZOrder::Top);
                batch.set_size(group, Size { w: 400.0, h: 400.0 });
                parent = group;
            }
            nodes.push(ModelNode {
                id: parent,
                kind: KindOf::Group,
                parent: None,
                position: Point::default(),
                size: (400.0, 400.0),
                snaps: false,
                translucent: false,
            });
            // The descriptions' table two short of full, by fills that draw nothing: the run's
            // third distinct description makes its node inert.
            for index in 0..DESCRIPTIONS as u32 - 2 {
                let fill = scene.new_node_id(Owner::Yuna);
                batch.create_fill(fill, Some(root), ZOrder::At(0));
                batch.set_description(fill, Some(&common::description(10_000 + index)));
            }
        }
        // A group of Yuna's own under the root, the root's size, shown while the scene is locked:
        // the lock's. The run's operations put nodes in it, and mark and move it, as any group.
        let lock = scene.new_node_id(Owner::Yuna);
        batch.create_group(lock, Some(root), ZOrder::Top);
        batch.set_size(lock, Size { w: 400.0, h: 400.0 });
        batch.set_shown_locked(lock, true);
        nodes.push(ModelNode {
            id: lock,
            kind: KindOf::Group,
            parent: Some(root),
            position: Point::default(),
            size: (400.0, 400.0),
            snaps: false,
            translucent: false,
        });
        scene
            .apply(&batch, &mut effects)
            .expect("the start applies");
        batch.clear();
        let (width, height) = if setting.large { LARGE } else { SMALL };
        let mut config = common::config(root, width, height, setting.scale);
        config.transform = Transform::ALL[usize::from(setting.transform) % 8];
        config.origin = Point {
            x: f64::from(setting.origin.0) / 16.0,
            y: f64::from(setting.origin.1) / 16.0,
        };
        config.frames_in_flight = setting.frames_in_flight;
        let view = scene.add_view(config).expect("a view");
        let capture_config = ViewConfig {
            filter: Filter {
                blank_never_captured: true,
                cursors: false,
            },
            copies: Some(view),
            ..config
        };
        let capture = scene.add_view(capture_config).expect("a capture");
        let reach = Reach {
            runs: 1,
            large: usize::from(setting.large),
            two_in_flight: usize::from(setting.frames_in_flight == 2),
            near_the_bounds: usize::from(setting.near_the_bounds),
            ..Reach::default()
        };
        Run {
            scene,
            batch,
            effects,
            view,
            config,
            nodes,
            contents: Contents::default(),
            buffers: HashMap::new(),
            sources: HashMap::new(),
            generations: HashMap::new(),
            keys: HashMap::new(),
            next_key: 1,
            next_buffer: 1,
            images: Vec::new(),
            frame: 0,
            out: Vec::new(),
            spread: if setting.large { 4.0 } else { 1.0 },
            reach,
            capture,
            capture_config,
            capture_images: Vec::new(),
            capture_out: Vec::new(),
            view_frame: 0,
        }
    }

    /// The view's image, before its transform, in logical units.
    fn logical_view(&self) -> (f64, f64) {
        let (width, height) = (f64::from(self.config.width), f64::from(self.config.height));
        let scale = self.config.scale.get();
        if self.config.transform.swaps_axes() {
            (height / scale, width / scale)
        } else {
            (width / scale, height / scale)
        }
    }

    fn pick(&self, pick: u8, kinds: Kinds, skip_root: bool) -> Option<usize> {
        let candidates: Vec<usize> = (usize::from(skip_root)..self.nodes.len())
            .filter(|&index| kinds(self.nodes[index].kind))
            .collect();
        if candidates.is_empty() {
            return None;
        }
        Some(candidates[usize::from(pick) % candidates.len()])
    }

    fn index_of(&self, id: NodeId) -> Option<usize> {
        self.nodes.iter().position(|node| node.id == id)
    }

    fn is_below(&self, node: NodeId, top: NodeId) -> bool {
        let mut current = Some(node);
        while let Some(at) = current {
            if at == top {
                return true;
            }
            current = self.index_of(at).and_then(|index| self.nodes[index].parent);
        }
        false
    }

    fn create(&mut self, parent: u8, z: u8, kind: KindOf) -> NodeId {
        let parent = self
            .pick(parent, GROUPS, false)
            .map(|index| self.nodes[index].id);
        let place = Rect::new(10.0, 9.5, 10.0, 8.0);
        self.create_at(parent, ZOrder::At(usize::from(z % 4)), kind, place)
    }

    /// Writes a node of `kind` created under `parent` at `place`.
    fn create_at(
        &mut self,
        parent: Option<NodeId>,
        z: ZOrder,
        kind: KindOf,
        place: Rect,
    ) -> NodeId {
        let id = self.scene.new_node_id(Owner::Client(ClientId(1)));
        match kind {
            KindOf::Group => self.batch.create_group(id, parent, z),
            KindOf::Surface => self.batch.create_surface(id, parent, z),
            KindOf::Fill => self.batch.create_fill(id, parent, z),
            KindOf::Snapshot(window) => {
                self.batch.create_snapshot(id, parent, z, window);
                self.freeze_contents(id, window);
            }
            KindOf::Preview(window) => self.batch.create_preview(id, parent, z, window),
        }
        self.batch.set_size(id, place.size());
        self.batch.set_position(
            id,
            Point {
                x: place.x,
                y: place.y,
            },
        );
        self.nodes.push(ModelNode {
            id,
            kind,
            parent,
            position: Point {
                x: place.x,
                y: place.y,
            },
            size: (place.w, place.h),
            snaps: false,
            translucent: false,
        });
        id
    }

    /// Keeps what the surfaces under `window` hold now for the snapshot `id` of it.
    fn freeze_contents(&mut self, id: NodeId, window: NodeId) {
        for node in &self.nodes {
            if let Some(content) = self.contents.live.get(&node.id)
                && self.is_below(node.id, window)
            {
                let frozen = self.contents.frozen.insert((id, node.id), content.clone());
                assert!(frozen.is_none(), "a snapshot freezes once");
            }
        }
    }

    /// Sets the fill at `index` to the palette's colour `colour`. A colour not wholly opaque
    /// takes the fill's opaque region away, as the core would.
    fn paint(&mut self, index: usize, colour: u8) {
        let colour = PALETTE[usize::from(colour) % PALETTE.len()];
        let id = self.nodes[index].id;
        self.batch.set_colour(id, colour);
        let translucent = colour.alpha < 1.0;
        if translucent {
            self.batch.set_opaque_region(id, &[]);
        }
        self.nodes[index].translucent = translucent;
    }

    fn interpret(&mut self, raw: &Raw) {
        match *raw {
            Raw::Group { parent, z, snaps } => {
                let id = self.create(parent, z, KindOf::Group);
                self.batch.set_snaps_corner(id, snaps);
                self.nodes.last_mut().expect("just made").snaps = snaps;
            }
            Raw::Surface { parent, z } => {
                // Most surfaces come with a buffer, as a client's first commit brings one.
                self.create(parent, z, KindOf::Surface);
                if z % 4 != 0 {
                    self.attach(self.nodes.len() - 1, z / 4, false, &[]);
                }
            }
            Raw::Fill { parent, z, colour } => {
                self.create(parent, z, KindOf::Fill);
                self.paint(self.nodes.len() - 1, colour);
            }
            Raw::Destroy { pick } => {
                let Some(index) = self.pick(pick, EVERY, true) else {
                    return;
                };
                let id = self.nodes[index].id;
                self.batch.destroy(id);
                let gone: Vec<NodeId> = self
                    .nodes
                    .iter()
                    .filter(|node| self.is_below(node.id, id))
                    .map(|node| node.id)
                    .collect();
                self.nodes.retain(|node| !gone.contains(&node.id));
                for node in gone {
                    self.contents.live.remove(&node);
                    self.contents
                        .frozen
                        .retain(|(snapshot, _), _| *snapshot != node);
                    self.buffers.remove(&node);
                    self.sources.remove(&node);
                }
            }
            Raw::Move { pick, parent, z } => {
                let (Some(index), Some(parent)) = (
                    self.pick(pick, EVERY, true),
                    self.pick(parent, GROUPS, false),
                ) else {
                    return;
                };
                let (id, parent) = (self.nodes[index].id, self.nodes[parent].id);
                if self.is_below(parent, id) {
                    return;
                }
                self.batch
                    .move_node(id, Some(parent), ZOrder::At(usize::from(z % 5)));
                self.nodes[index].parent = Some(parent);
            }
            Raw::Position { pick, x, y } => {
                if let Some(index) = self.pick(pick, EVERY, true) {
                    let position = Point {
                        x: f64::from(x) / 8.0 * self.spread,
                        y: f64::from(y) / 8.0 * self.spread,
                    };
                    self.batch.set_position(self.nodes[index].id, position);
                    self.nodes[index].position = position;
                }
            }
            Raw::Size { pick, w, h } => {
                if let Some(index) = self.pick(pick, EVERY, true) {
                    let grow = (self.spread / 2.0).max(1.0);
                    let size = (f64::from(w) / 4.0 * grow, f64::from(h) / 4.0 * grow);
                    self.batch.set_size(
                        self.nodes[index].id,
                        Size {
                            w: size.0,
                            h: size.1,
                        },
                    );
                    self.nodes[index].size = size;
                }
            }
            Raw::Opacity { pick, level } => {
                if let Some(index) = self.pick(pick, EVERY, true) {
                    let opacity = [0.0, 0.25, 0.5, 1.0, 1.0, 1.0][usize::from(level) % 6];
                    self.batch.set_opacity(self.nodes[index].id, opacity);
                }
            }
            Raw::Opaque { pick, shape } => {
                let Some(index) = self.pick(pick, DRAWING, false) else {
                    return;
                };
                let (w, h) = self.nodes[index].size;
                let rects: Vec<Rect> = match shape % 4 {
                    _ if self.nodes[index].translucent => Vec::new(),
                    0 => Vec::new(),
                    1 => vec![Rect::new(0.0, 0.0, w, h)],
                    2 => vec![Rect::new(0.0, 0.0, w / 2.0, h)],
                    _ => vec![
                        Rect::new(0.0, 0.0, w, h / 3.0),
                        Rect::new(w / 4.0, h / 2.0, w / 2.0, h / 2.0),
                    ],
                };
                self.batch.set_opaque_region(self.nodes[index].id, &rects);
            }
            Raw::Radius { pick, radius } => {
                if let Some(index) = self.pick(pick, ROUNDED, false) {
                    let radius = [0.0, 1.5, 3.0, 10.0][usize::from(radius) % 4];
                    self.batch.set_corner_radius(self.nodes[index].id, radius);
                }
            }
            Raw::Clip { pick, clip } => {
                if let Some(index) = self.pick(pick, EVERY, true) {
                    let clip = clip.map(|(x, y, w, h)| {
                        Rect::new(
                            f64::from(x % 64) / 8.0 - 2.0,
                            f64::from(y % 64) / 8.0 - 2.0,
                            f64::from(w % 96) / 4.0,
                            f64::from(h % 96) / 4.0,
                        )
                    });
                    self.batch.set_clip(self.nodes[index].id, clip);
                }
            }
            Raw::Buffer {
                pick,
                size,
                none,
                ref damage,
            } => {
                if let Some(index) = self.pick(pick, SURFACES, false) {
                    self.attach(index, size, none, damage);
                }
            }
            Raw::Damage { pick, ref damage } => {
                let Some(index) = self.pick(pick, SURFACES, false) else {
                    return;
                };
                let id = self.nodes[index].id;
                let generation = self.next_generation(id);
                let rects = buffer_rects(damage);
                self.batch.damage_surface(id, generation, &rects);
                if let Some(content) = self.contents.live.get_mut(&id) {
                    for rect in rects {
                        content.damage(rect, generation);
                    }
                }
            }
            Raw::Source { pick, source } => {
                let Some(index) = self.pick(pick, SURFACES, false) else {
                    return;
                };
                let id = self.nodes[index].id;
                let Some(&(width, height)) = self.buffers.get(&id) else {
                    return;
                };
                let source = source.map(|(x, y, w, h)| {
                    let x = f64::from(u32::from(x) % (width * 4)) / 4.0;
                    let y = f64::from(u32::from(y) % (height * 4)) / 4.0;
                    let w = (f64::from(w % 64) / 4.0 + 0.25).min(f64::from(width) - x);
                    let h = (f64::from(h % 64) / 4.0 + 0.25).min(f64::from(height) - y);
                    BufferSourceRect { x, y, w, h }
                });
                let source = source.filter(|source| source.w > 0.0 && source.h > 0.0);
                self.batch.set_source(id, source);
                match source {
                    Some(source) => self.sources.insert(id, source),
                    None => self.sources.remove(&id),
                };
            }
            Raw::BufferTransform { pick, transform } => {
                if let Some(index) = self.pick(pick, SURFACES, false) {
                    self.batch.set_buffer_transform(
                        self.nodes[index].id,
                        Transform::ALL[usize::from(transform) % 8],
                    );
                }
            }
            Raw::Placement { pick, which } => {
                if let Some(index) = self.pick(pick, SURFACES, false) {
                    let placement =
                        [Placement::Edges, Placement::Root, Placement::X11][usize::from(which) % 3];
                    self.batch.set_placement(self.nodes[index].id, placement);
                }
            }
            Raw::Axis { pick, axis } => {
                if let Some(index) = self.pick(pick, GROUPS, false) {
                    let axis =
                        [None, Some(Axis::Horizontal), Some(Axis::Vertical)][usize::from(axis) % 3];
                    self.batch.set_axis(self.nodes[index].id, axis);
                }
            }
            Raw::Snaps { pick, snaps } => {
                if let Some(index) = self.pick(pick, GROUPS, false) {
                    self.batch.set_snaps_corner(self.nodes[index].id, snaps);
                    self.nodes[index].snaps = snaps;
                }
            }
            Raw::Colour { pick, colour } => {
                if let Some(index) = self.pick(pick, FILLS, false) {
                    self.paint(index, colour);
                }
            }
            Raw::Description { pick, which } => {
                if let Some(index) = self.pick(pick, DRAWING, false) {
                    let description = which.map(description);
                    self.batch
                        .set_description(self.nodes[index].id, description.as_ref());
                }
            }
            Raw::Tiles {
                count,
                shape,
                colour,
                radius,
            } => self.tiles(count, shape, colour, radius),
            Raw::Strip {
                count,
                colour,
                vertical,
            } => self.strip(count, colour, vertical),
            Raw::NeverCaptured { pick, never } => {
                if let Some(index) = self.pick(pick, EVERY, false) {
                    self.batch.set_never_captured(self.nodes[index].id, never);
                }
            }
            Raw::Cursor { pick, cursor } => {
                if let Some(index) = self.pick(pick, EVERY, false) {
                    self.batch.set_cursor(self.nodes[index].id, cursor);
                }
            }
            Raw::Freeze {
                window,
                preview,
                elsewhere,
                z,
            } => {
                let Some(window) = self.pick(window, GROUPS, true) else {
                    return;
                };
                let window = self.nodes[window].clone();
                let kind = if preview {
                    KindOf::Preview(window.id)
                } else {
                    KindOf::Snapshot(window.id)
                };
                let Point { x, y } = window.position;
                let (parent, place) = match elsewhere {
                    None => {
                        // Groups the run knows without their parent lie in the bounds' chain.
                        let parent = window.parent.unwrap_or(self.nodes[0].id);
                        (parent, Rect::new(x, y, window.size.0, window.size.1))
                    }
                    Some((parent, w, h)) => {
                        let parent = self.pick(parent, GROUPS, false).expect("the root");
                        let (w, h) = (f64::from(w) / 4.0, f64::from(h) / 4.0);
                        let place = Rect::new(x + 3.5, y, w * self.spread, h * self.spread);
                        (self.nodes[parent].id, place)
                    }
                };
                let z = ZOrder::At(usize::from(z % 6));
                self.create_at(Some(parent), z, kind, place);
                self.reach.snapshots += usize::from(!preview);
                self.reach.previews += usize::from(preview);
            }
            Raw::Lock { locked } => self.batch.set_locked(locked),
        }
    }

    /// Puts a snapshot and a preview of some groups at the group's own place, and checks that each
    /// draws exactly the entries the group draws: both views' too, whose lists stay right.
    fn check_twins(&mut self) -> Result<(), TestCaseError> {
        self.batch.clear();
        self.batch.set_locked(false);
        let groups: Vec<ModelNode> = (self.nodes.iter().skip(1))
            .filter(|node| node.kind == KindOf::Group && node.parent.is_some())
            .take(4)
            .cloned()
            .collect();
        let mut twins = Vec::new();
        for group in groups {
            let place = Rect::new(
                group.position.x,
                group.position.y,
                group.size.0,
                group.size.1,
            );
            for kind in [KindOf::Snapshot(group.id), KindOf::Preview(group.id)] {
                // A preview always snaps its corner: it lies as its group does when that does too.
                if matches!(kind, KindOf::Preview(_)) && !group.snaps {
                    continue;
                }
                let twin = self.create_at(group.parent, ZOrder::Top, kind, place);
                twins.push((twin, group.id));
            }
        }
        let applied = self.scene.apply(&self.batch, &mut self.effects);
        prop_assert!(applied.is_ok(), "the twins were refused: {applied:?}");
        let view = self.scene.add_view(self.config).expect("room for a view");
        let list = common::latch(&mut self.scene, view, 0);
        let direct = common::entries_direct(&list);
        for (twin, group) in twins {
            // The snapshots and the previews in the group are not drawn through another.
            let own: Vec<_> = (direct.iter())
                .filter(|entry| self.is_below(entry.node, group))
                .map(|entry| common::look(entry))
                .collect();
            let through: Vec<_> = common::entries_through(&list, twin)
                .iter()
                .map(common::look)
                .collect();
            prop_assert_eq!(&through, &own, "{:?} does not draw {:?}", twin, group);
            self.reach.twins_checked += 1;
            self.reach.twins_entries += own.len();
        }
        self.scene.return_list(list, &mut self.effects);
        self.scene.remove_view(view).expect("the new view");
        self.step(&[], false)
    }

    /// Writes an ordered group under the root, across and past the view, holding 130 to 385 fills
    /// along its axis at places that repeat and overlap, in no order of creation: more than one
    /// chunk of children, so that the ordered walk's binary search and the chunks' upkeep are
    /// judged by the rasteriser as later batches move the fills along the strip.
    fn strip(&mut self, count: u8, colour: u8, vertical: bool) {
        let root = self.nodes[0].id;
        let (width, height) = self.logical_view();
        // Twice the view along its axis, starting half a view before it, as a scrolled strip: a
        // child that starts before the view and reaches into it is found by the walk's reach back.
        let place = if vertical {
            Rect::new(8.0, 8.0 - height / 2.0, width, 2.0 * height)
        } else {
            Rect::new(8.0 - width / 2.0, 8.0, 2.0 * width, height)
        };
        let strip = self.create_at(Some(root), ZOrder::Top, KindOf::Group, place);
        let axis = if vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        self.batch.set_axis(strip, Some(axis));
        let count = 130 + usize::from(count);
        let along = if vertical { place.h } else { place.w };
        for child in 0..count {
            // A scattered place along the axis, a fraction in, so that places repeat and overlap.
            let at = ((child * 37) % count) as f64 * along / count as f64 + 0.25;
            let length = along / count as f64 * (1.0 + (child % 3) as f64);
            let place = if vertical {
                Rect::new(0.0, at, width / 2.0, length)
            } else {
                Rect::new(at, 0.0, length, height / 2.0)
            };
            let id = self.create_at(Some(strip), ZOrder::Top, KindOf::Fill, place);
            let index = self.nodes.len() - 1;
            self.paint(index, colour.wrapping_add(child as u8));
            if !self.nodes[index].translucent {
                self.batch
                    .set_opaque_region(id, &[Rect::new(0.0, 0.0, place.w, place.h)]);
            }
        }
        self.reach.strip_children += count;
    }

    /// Writes fills under the root in rows across the view, each with an opaque region of one or
    /// two rectangles, or none, and perhaps rounded corners: up to four opaque pieces each. The
    /// small view takes 4 to 12, in rows of four; the large one 8 to 24, in rows of six, so that
    /// a few such batches pass the hidden region's 64 rectangles.
    fn tiles(&mut self, count: u8, shape: u8, colour: u8, radius: u8) {
        let root = self.nodes[0].id;
        let (width, height) = self.logical_view();
        let (columns, rows, count) = if self.spread > 1.0 {
            (6, 4, usize::from(count % 17) + 8)
        } else {
            (4, 3, usize::from(count % 9) + 4)
        };
        let (step_x, step_y) = (width / columns as f64, height / rows as f64);
        let radius = [0.0, 1.5, 3.0][usize::from(radius) % 3];
        for tile in 0..count {
            // The view sees its root in its own space, the root's position (-8, -8) not counted:
            // tiles start 8 units and a fraction from the root's corner, 0 to 16 units into the
            // view, whose origin lies within 8 units of that corner.
            let place = Rect::new(
                8.0 + (tile % columns) as f64 * step_x + 0.25,
                8.0 + (tile / columns) as f64 * step_y + 0.5,
                step_x * 0.8,
                step_y * 0.8,
            );
            let id = self.create_at(Some(root), ZOrder::Top, KindOf::Fill, place);
            let index = self.nodes.len() - 1;
            self.paint(index, colour.wrapping_add(tile as u8));
            if radius > 0.0 {
                self.batch.set_corner_radius(id, radius);
            }
            if !self.nodes[index].translucent {
                let (w, h) = (place.w, place.h);
                let rects = match shape % 3 {
                    0 => vec![Rect::new(0.0, 0.0, w, h)],
                    1 => vec![
                        Rect::new(0.0, 0.0, w, h / 3.0),
                        Rect::new(w / 4.0, h / 2.0, w / 2.0, h / 2.0),
                    ],
                    _ => Vec::new(),
                };
                self.batch.set_opaque_region(id, &rects);
            }
            self.reach.tiles += 1;
        }
    }

    /// Sets a buffer, or none, on the surface at `index`, with `damage`.
    fn attach(&mut self, index: usize, size: u8, none: bool, damage: &[(u8, u8, u8, u8)]) {
        let id = self.nodes[index].id;
        let generation = self.next_generation(id);
        let rects = buffer_rects(damage);
        if none {
            self.batch.set_buffer(id, None, generation, &rects);
            self.buffers.remove(&id);
            self.contents.live.remove(&id);
            return;
        }
        let (width, height) = SIZES[usize::from(size) % SIZES.len()];
        let buffer = NewBuffer {
            id: BufferId(self.next_buffer),
            size: BufferSize { width, height },
            bytes: 4 * u64::from(width) * u64::from(height),
        };
        self.next_buffer += 1;
        self.batch.set_buffer(id, Some(buffer), generation, &rects);
        let key = self.key_of(id);
        let same_size = self.buffers.get(&id) == Some(&(width, height));
        if same_size && let Some(content) = self.contents.live.get_mut(&id) {
            for rect in rects {
                content.damage(rect, generation);
            }
        } else {
            self.contents
                .live
                .insert(id, Content2d::new(key, width, height, generation));
        }
        self.buffers.insert(id, (width, height));
        // A source must lie inside the buffer: the core's protocol checks see to it.
        if let Some(source) = self.sources.get(&id)
            && (source.x + source.w > f64::from(width) || source.y + source.h > f64::from(height))
        {
            self.batch.set_source(id, None);
            self.sources.remove(&id);
        }
    }

    fn next_generation(&mut self, id: NodeId) -> u64 {
        let generation = self.generations.entry(id).or_insert(0);
        *generation += 1;
        *generation
    }

    fn key_of(&mut self, id: NodeId) -> u64 {
        if let Some(&key) = self.keys.get(&id) {
            return key;
        }
        let key = self.next_key;
        self.next_key += 1;
        self.keys.insert(id, key);
        key
    }

    /// Applies one batch, latches and checks the list against the rasteriser. With two frames in
    /// flight, one list stays out between two latches: once the latch makes two, the newer is
    /// returned if `newer_first`, out of order, or else the older.
    fn step(&mut self, raws: &[Raw], newer_first: bool) -> Result<(), TestCaseError> {
        self.batch.clear();
        for raw in raws {
            self.interpret(raw);
        }
        let applied = self.scene.apply(&self.batch, &mut self.effects);
        prop_assert!(applied.is_ok(), "a valid batch was refused: {applied:?}");
        self.reach.made_inert += self.effects.inert().len();
        self.frame += 1;
        match self
            .scene
            .latch(self.view, FrameId(self.frame), &mut self.effects)
        {
            Ok(Latch::List(list)) => {
                self.check(&list)?;
                self.view_frame = self.frame;
                self.count_locked(&list);
                self.out.push(list);
                if self.out.len() >= usize::from(self.config.frames_in_flight) {
                    let newest = self.out.len() - 1;
                    let index = if newer_first { newest } else { 0 };
                    if index != 0 {
                        self.reach.returned_out_of_order += 1;
                    }
                    let list = self.out.remove(index);
                    self.scene.return_list(list, &mut self.effects);
                }
            }
            Ok(Latch::Unchanged) => {
                // A new view of the same scene draws exactly the last image.
                let fresh = self.scene.add_view(self.config).expect("room for a view");
                let list = common::latch(&mut self.scene, fresh, 0);
                let now = common::draw_whole(&list, &self.contents);
                prop_assert!(
                    self.images.last() == Some(&now),
                    "a latch found nothing changed, but the scene shows something else"
                );
                self.scene.return_list(list, &mut self.effects);
                self.scene.remove_view(fresh).expect("the new view");
            }
            other => {
                return Err(TestCaseError::fail(format!(
                    "a view with fewer lists out than its frames in flight latched {other:?}"
                )));
            }
        }
        self.step_capture(newer_first)
    }

    /// Latches the capture after the first view and checks its list as the first view's is
    /// checked; a list that names the first view's frame to copy must draw that frame's image.
    /// Its lists out are returned as the first view's are.
    fn step_capture(&mut self, newer_first: bool) -> Result<(), TestCaseError> {
        match self
            .scene
            .latch(self.capture, FrameId(self.frame), &mut self.effects)
        {
            Ok(Latch::List(list)) => {
                let whole = check_list(&list, &self.contents, &mut self.capture_images)?;
                self.reach.capture_lists_checked += 1;
                self.reach.blanks_drawn += list
                    .entries()
                    .iter()
                    .filter(|entry| entry.content == Content::Fill(common::BLACK))
                    .count();
                self.count_locked(&list);
                if let Some((view, frame)) = list.copy_of() {
                    prop_assert_eq!(view, self.view);
                    prop_assert_eq!(frame, FrameId(self.view_frame));
                    prop_assert!(
                        self.images.last() == Some(&whole),
                        "the capture names the first view's frame {frame:?}, whose image differs"
                    );
                    self.reach.copies_checked += 1;
                }
                self.capture_out.push(list);
                if self.capture_out.len() >= usize::from(self.capture_config.frames_in_flight) {
                    let newest = self.capture_out.len() - 1;
                    let index = if newer_first { newest } else { 0 };
                    let list = self.capture_out.remove(index);
                    self.scene.return_list(list, &mut self.effects);
                }
            }
            Ok(Latch::Unchanged) => {
                // A new capture of the same scene draws exactly its last image.
                let fresh = self
                    .scene
                    .add_view(self.capture_config)
                    .expect("room for a view");
                let list = common::latch(&mut self.scene, fresh, 0);
                let now = common::draw_whole(&list, &self.contents);
                prop_assert!(
                    self.capture_images.last() == Some(&now),
                    "the capture found nothing changed, but the scene shows it something else"
                );
                self.scene.return_list(list, &mut self.effects);
                self.scene.remove_view(fresh).expect("the new view");
            }
            other => {
                return Err(TestCaseError::fail(format!(
                    "a capture with fewer lists out than its frames in flight latched {other:?}"
                )));
            }
        }
        Ok(())
    }

    /// Counts a list latched while the scene was locked, and what it drew.
    fn count_locked(&mut self, list: &RenderList) {
        if list.locked() {
            self.reach.locked_lists += 1;
            self.reach.entries_drawn_locked += list.entries().len();
        }
    }

    /// Checks `list` against the rasteriser: for every age it knows, the image of that age
    /// redrawn inside its damage is the list drawn whole.
    fn check(&mut self, list: &RenderList) -> Result<(), TestCaseError> {
        self.count(list);
        let whole = common::draw_whole(list, &self.contents);
        prop_assert_eq!(common::layered_though_flat(list), None);
        for entry in list.entries() {
            if let Some(damage) = entry.damage {
                prop_assert!(
                    inside(&damage, &entry.visible),
                    "an entry's damage {damage:?} passes its visible region {:?}",
                    entry.visible
                );
            }
        }
        for age in 1..=yuna_scene::BUFFER_AGES {
            let Damage::Rects(rects) = list.damage(age) else {
                continue;
            };
            prop_assert!(
                age <= self.images.len(),
                "age {age} known after {} images",
                self.images.len()
            );
            if rects.len() == DAMAGE_RECTS {
                self.reach.ages_at_their_bound += 1;
            }
            let older = &self.images[self.images.len() - age];
            if let Some(first) = common::redrawn_differs(&whole, older, rects, list.size().0) {
                return Err(TestCaseError::fail(format!(
                    "age {age}: the image redrawn inside {rects:?} differs from the whole first \
                     at pixel {first:?}"
                )));
            }
        }
        self.images.push(whole);
        if self.images.len() > yuna_scene::BUFFER_AGES + 1 {
            self.images.remove(0);
        }
        Ok(())
    }

    /// Counts what `list` reaches.
    fn count(&mut self, list: &RenderList) {
        let reach = &mut self.reach;
        reach.lists_checked += 1;
        let entries = list.entries();
        for group in list.groups() {
            if group.apart {
                reach.groups_apart += 1;
            } else {
                reach.groups_flat += 1;
            }
        }
        for run in list.throughs() {
            match run.through {
                Through::Snapshot(_) => reach.entries_through_snapshots += run.entries.len(),
                Through::Preview(_) => reach.entries_through_previews += run.entries.len(),
            }
        }
        reach.entries_with_a_description += entries
            .iter()
            .filter(|entry| entry.description.is_some())
            .count();
        reach.translucent_fills_drawn += entries
            .iter()
            .filter(|entry| matches!(entry.content, Content::Fill(colour) if colour.alpha < 1.0))
            .count();
    }
}

/// Checks `list` against the rasteriser as [`Run::check`] checks the first view's, `images` the
/// whole images of its view's last lists: every entry's damage inside its visible region, and
/// for every age it knows, the image of that age redrawn inside its damage the list drawn whole.
/// Keeps the list drawn whole in `images`, and gives it.
fn check_list(
    list: &RenderList,
    contents: &Contents,
    images: &mut Vec<Image>,
) -> Result<Image, TestCaseError> {
    let whole = common::draw_whole(list, contents);
    prop_assert_eq!(common::layered_though_flat(list), None);
    for entry in list.entries() {
        if let Some(damage) = entry.damage {
            prop_assert!(
                inside(&damage, &entry.visible),
                "an entry's damage {damage:?} passes its visible region {:?}",
                entry.visible
            );
        }
    }
    for age in 1..=yuna_scene::BUFFER_AGES {
        let Damage::Rects(rects) = list.damage(age) else {
            continue;
        };
        prop_assert!(
            age <= images.len(),
            "age {age} known after {} images",
            images.len()
        );
        let older = &images[images.len() - age];
        if let Some(first) = common::redrawn_differs(&whole, older, rects, list.size().0) {
            return Err(TestCaseError::fail(format!(
                "age {age}: the image redrawn inside {rects:?} differs from the whole first at \
                 pixel {first:?}"
            )));
        }
    }
    images.push(whole.clone());
    if images.len() > yuna_scene::BUFFER_AGES + 1 {
        images.remove(0);
    }
    Ok(whole)
}

fn buffer_rects(damage: &[(u8, u8, u8, u8)]) -> Vec<BufferRect> {
    damage
        .iter()
        .map(|&(x, y, w, h)| BufferRect {
            x: u32::from(x % 20),
            y: u32::from(y % 16),
            width: u32::from(w % 10),
            height: u32::from(h % 10),
        })
        .collect()
}

fn inside(inner: &yuna_types::PixelRect, outer: &yuna_types::PixelRect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

#[test]
fn a_frame_redrawn_inside_its_damage_equals_the_frame_drawn_whole_at_every_age() {
    let cases = common::cases(256);
    let mut runner = TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    });
    let strategy = (
        setting(),
        proptest::collection::vec(
            (
                proptest::collection::vec(raw(), 1..8),
                proptest::bool::weighted(0.5),
            ),
            1..28,
        ),
    );
    let reach = RefCell::new(Reach::default());
    runner
        .run(&strategy, |(setting, batches)| {
            let mut run = Run::new(&setting);
            let checked = batches
                .iter()
                .try_for_each(|(batch, newer_first)| run.step(batch, *newer_first))
                .and_then(|()| run.check_twins());
            reach.borrow_mut().add(&run.reach);
            checked
        })
        .unwrap();
    // How often the runs, shrinking included, reached what they are for.
    eprintln!("{cases} cases: {:#?}", reach.borrow());
}
