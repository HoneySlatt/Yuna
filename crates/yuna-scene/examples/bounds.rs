//! The scene's memory at ADR-0188's bounds, for DHAT: each part builds a scene up to a bound, so
//! that DHAT's peak (`At t-gmax`) is that scene's memory. It counts; it times nothing.
//!
//! ```sh
//! valgrind --tool=dhat target/release/examples/bounds <part>
//! ```
//!
//! The parts:
//!
//! - `empty`: a scene with its root alone, the base to subtract;
//! - `nodes`: every node the bounds allow: 16 clients of 4,096 nodes each (65,536), and Yuna's
//!   4,096 more, each client's a group holding surfaces, each surface with a buffer;
//! - `one-view`: `nodes`, and one view of two frames in flight with two full lists out, 16,384
//!   entries each, its records and damage rings full;
//! - `views`: `nodes`, and the 16 views a scene holds, each as `one-view`'s;
//! - `one-preview`: `one-view`, its view rooted at a preview of the root: every entry of its lists
//!   is drawn through the preview, and recorded so;
//! - `windows`: 16 clients of 2,048 nodes each, a group holding surfaces with a buffer, the base
//!   to subtract from `snapshots`;
//! - `snapshots`: `windows`, and every node the snapshots may freeze: 32 snapshots of 2,048 nodes
//!   owned by the clients (65,536 nodes), and as many Yuna's own;
//! - `desktop`: a usual desktop: 150 windows of a surface and a subsurface on one view.

use std::process::ExitCode;

use yuna_scene::{
    Batch, BufferSize, Effects, Latch, NewBuffer, NodeId, Owner, RenderList, Scene, SceneId,
    ViewConfig, ViewId, ZOrder,
};
use yuna_types::{BufferId, ClientId, FrameId, Point, Rect, Scale, Size, Transform};

/// The clients that fill the clients' bound, each to its own bound.
const CLIENTS: u64 = (yuna_scene::CLIENT_NODES / yuna_scene::NODES_PER_CLIENT) as u64;

/// Half the nodes one client may hold.
const HALF_A_CLIENT: usize = yuna_scene::NODES_PER_CLIENT / 2;

fn main() -> ExitCode {
    let part = std::env::args().nth(1).unwrap_or_default();
    let mut bench = Bench::new();
    match part.as_str() {
        "empty" => {}
        "nodes" => bench.fill_nodes(),
        "one-view" => {
            bench.fill_nodes();
            bench.full_views(bench.root, 1);
        }
        "one-preview" => {
            bench.fill_nodes();
            let preview = bench.preview_of_all();
            bench.full_views(preview, 1);
        }
        "windows" => bench.windows(),
        "snapshots" => {
            bench.windows();
            bench.full_snapshots();
        }
        "views" => {
            bench.fill_nodes();
            bench.full_views(bench.root, yuna_scene::VIEWS);
        }
        "desktop" => bench.desktop(),
        _ => {
            eprintln!(
                "usage: bounds empty|nodes|one-view|views|one-preview|windows|snapshots|desktop"
            );
            return ExitCode::from(2);
        }
    }
    println!(
        "{part}: {} nodes, {} frozen, {} views, {} lists out",
        bench.nodes,
        bench.scene.client_snapshots().nodes + bench.scene.snapshots_of(Owner::Yuna).nodes,
        bench.views.len(),
        bench.out.len()
    );
    ExitCode::SUCCESS
}

struct Bench {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    root: NodeId,
    next_buffer: u64,
    /// The content generation every surface holds: all commit together.
    generation: u64,
    nodes: usize,
    views: Vec<ViewId>,
    /// The lists kept out, so that their memory counts at the peak.
    out: Vec<RenderList>,
}

impl Bench {
    fn new() -> Bench {
        let mut scene = Scene::new(SceneId(1));
        let root = scene.new_node_id(Owner::Yuna);
        let mut batch = Batch::new();
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, Size { w: 1.0e6, h: 1.0e6 });
        let mut bench = Bench {
            scene,
            batch,
            effects: Effects::new(),
            root,
            next_buffer: 0,
            generation: 1,
            nodes: 1,
            views: Vec::new(),
            out: Vec::new(),
        };
        bench.apply();
        bench
    }

    fn apply(&mut self) {
        if let Err(refusal) = self.scene.apply(&self.batch, &mut self.effects) {
            panic!("a batch was refused: {refusal:?}");
        }
        self.batch.clear();
    }

    fn buffer(&mut self) -> NewBuffer {
        self.next_buffer += 1;
        NewBuffer {
            id: BufferId(self.next_buffer),
            size: BufferSize {
                width: 4,
                height: 4,
            },
            bytes: 64,
        }
    }

    /// A group of `owner` under the root, holding `surfaces` surfaces of 2 × 2 units on a grid of
    /// 256 columns, each with a buffer: every one drawn by a view of the whole grid.
    fn group_of(&mut self, owner: Owner, surfaces: usize, first: usize) {
        let group = self.scene.new_node_id(owner);
        self.batch.create_group(group, Some(self.root), ZOrder::Top);
        self.batch.set_size(group, Size { w: 1.0e6, h: 1.0e6 });
        for index in first..first + surfaces {
            let surface = self.scene.new_node_id(owner);
            self.batch.create_surface(surface, Some(group), ZOrder::Top);
            self.batch.set_position(
                surface,
                Point {
                    x: (index % 256) as f64 * 2.0,
                    y: (index / 256) as f64 * 2.0,
                },
            );
            self.batch.set_size(surface, Size { w: 2.0, h: 2.0 });
            let buffer = self.buffer();
            self.batch.set_buffer(surface, Some(buffer), 1, &[]);
        }
        self.apply();
        self.nodes += surfaces + 1;
    }

    fn fill_nodes(&mut self) {
        let per_client = yuna_scene::NODES_PER_CLIENT - 1;
        for client in 0..CLIENTS {
            let owner = Owner::Client(ClientId(client + 1));
            self.group_of(owner, per_client, client as usize * per_client);
        }
        // Yuna's own, the root already among them.
        self.group_of(Owner::Yuna, yuna_scene::YUNA_NODES - 2, 0);
    }

    /// A preview of the root in the root, its size: what draws every surface through one.
    fn preview_of_all(&mut self) -> NodeId {
        // Its node is one of Yuna's, all taken: one is given back first.
        let groups: Vec<NodeId> = self.scene.children(self.root).collect();
        let own = groups.last().and_then(|&group| {
            let mut held = self.scene.children(group);
            held.next()
        });
        self.batch.destroy(own.expect("a surface of Yuna's own"));
        self.apply();
        let preview = self.scene.new_node_id(Owner::Yuna);
        let root = self.root;
        self.batch
            .create_preview(preview, Some(root), ZOrder::Top, root);
        self.batch.set_size(preview, Size { w: 1.0e6, h: 1.0e6 });
        self.apply();
        preview
    }

    /// Clients that hold half their nodes each, as many as the snapshots' bound takes twice over.
    fn windows(&mut self) {
        let surfaces = HALF_A_CLIENT - 1;
        for client in 0..CLIENTS {
            let owner = Owner::Client(ClientId(client + 1));
            self.group_of(owner, surfaces, client as usize * surfaces);
        }
    }

    /// Snapshots of the clients' groups up to the bound on the nodes frozen: the clients', then
    /// Yuna's own.
    fn full_snapshots(&mut self) {
        self.scene.set_snapshot_budget(u64::MAX);
        let groups: Vec<NodeId> = self.scene.children(self.root).collect();
        let count = yuna_scene::SNAPSHOT_NODES / HALF_A_CLIENT;
        for index in 0..2 * count {
            let client = Owner::Client(ClientId(index as u64 % CLIENTS + 1));
            let owner = if index < count { client } else { Owner::Yuna };
            let snapshot = self.scene.new_node_id(owner);
            let group = groups[index % groups.len()];
            self.batch
                .create_snapshot(snapshot, Some(self.root), ZOrder::Top, group);
            self.apply();
            assert!(self.effects.inert().is_empty(), "within the bounds");
        }
    }

    /// `count` views of the whole grid, drawn from `root`, 512 × 640 pixels at scale 1 for 256 columns of 2 units:
    /// their lists reach their bound of entries. Two frames in flight: every surface commits
    /// before each frame, each view latches past its buffer ages, and keeps its last two lists
    /// out, as a renderer would hold them.
    fn full_views(&mut self, root: NodeId, count: usize) {
        for _ in 0..count {
            let view = self
                .scene
                .add_view(ViewConfig {
                    root,
                    origin: Point { x: 0.0, y: 0.0 },
                    scale: Scale::ONE,
                    transform: Transform::Normal,
                    width: 512,
                    height: 640,
                    frames_in_flight: 2,
                    steps: yuna_colour::steps::FinalSteps::NONE,
                    target: yuna_colour::steps::BlendTarget::new(
                        yuna_colour::description::NamedPrimaries::Srgb.chromaticities(),
                        yuna_colour::steps::BlendFormat::Unorm8,
                        8,
                    )
                    .expect("an sRGB target"),
                    filter: yuna_scene::Filter::OUTPUT,
                    copies: None,
                })
                .expect("a view within the bound");
            self.views.push(view);
        }
        let mut out: Vec<Vec<RenderList>> = (0..count).map(|_| Vec::new()).collect();
        for frame in 0..yuna_scene::BUFFER_AGES as u64 + 2 {
            if frame > 0 {
                self.commit_everything();
            }
            for (index, &view) in self.views.iter().enumerate() {
                let held = &mut out[index];
                if held.len() == 2 {
                    let oldest = held.remove(0);
                    self.scene.return_list(oldest, &mut self.effects);
                }
                match self
                    .scene
                    .latch(view, FrameId(frame), &mut self.effects)
                    .expect("the view")
                {
                    Latch::List(list) => held.push(list),
                    other => panic!("frame {frame} gave {other:?}"),
                }
            }
        }
        self.out.extend(out.into_iter().flatten());
    }

    fn commit_everything(&mut self) {
        self.generation += 1;
        let damage = [yuna_types::BufferRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        }];
        for id in self.surfaces() {
            self.batch.damage_surface(id, self.generation, &damage);
        }
        self.apply();
    }

    fn surfaces(&self) -> Vec<NodeId> {
        let mut found = Vec::new();
        for group in self.scene.children(self.root).collect::<Vec<_>>() {
            // A preview holds no node.
            found.extend(self.scene.children(group));
        }
        found
    }

    /// A usual desktop: 150 windows of a group, a surface and a subsurface, on a 4K view at 1.5.
    fn desktop(&mut self) {
        for index in 0..150_u64 {
            let owner = Owner::Client(ClientId(index / 10 + 1));
            let place = Rect::new(
                (index % 15) as f64 * 165.0,
                (index / 15) as f64 * 140.0,
                160.0,
                136.0,
            );
            let group = self.scene.new_node_id(owner);
            let surface = self.scene.new_node_id(owner);
            let subsurface = self.scene.new_node_id(owner);
            self.batch.create_group(group, Some(self.root), ZOrder::Top);
            self.batch.set_snaps_corner(group, true);
            self.batch.set_position(
                group,
                Point {
                    x: place.x,
                    y: place.y,
                },
            );
            self.batch.set_size(group, place.size());
            self.batch.create_surface(surface, Some(group), ZOrder::Top);
            self.batch.set_size(surface, place.size());
            self.batch
                .create_surface(subsurface, Some(group), ZOrder::Top);
            self.batch.set_size(subsurface, Size { w: 37.0, h: 20.0 });
            let (buffer, sub) = (self.buffer(), self.buffer());
            self.batch.set_buffer(surface, Some(buffer), 1, &[]);
            self.batch.set_buffer(subsurface, Some(sub), 1, &[]);
            self.nodes += 3;
        }
        self.apply();
        let view = self
            .scene
            .add_view(ViewConfig {
                root: self.root,
                origin: Point { x: 0.0, y: 0.0 },
                scale: Scale::from_120ths(180).expect("1.5"),
                transform: Transform::Normal,
                width: 3840,
                height: 2160,
                frames_in_flight: 2,
                steps: yuna_colour::steps::FinalSteps::NONE,
                target: yuna_colour::steps::BlendTarget::new(
                    yuna_colour::description::NamedPrimaries::Srgb.chromaticities(),
                    yuna_colour::steps::BlendFormat::Unorm8,
                    8,
                )
                .expect("an sRGB target"),
                filter: yuna_scene::Filter::OUTPUT,
                copies: None,
            })
            .expect("a view");
        self.views.push(view);
        match self
            .scene
            .latch(view, FrameId(1), &mut self.effects)
            .expect("the view")
        {
            Latch::List(list) => self.out.push(list),
            other => panic!("the first frame gave {other:?}"),
        }
    }
}
