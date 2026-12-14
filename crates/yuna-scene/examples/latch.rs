//! The latch's cases of ADR-0189, for callgrind and DHAT: each sets a scene up, then runs one
//! case a fixed number of times, timed by nothing, so that the instructions and the allocations
//! counted are those of the case, which the machine's load does not move.
//!
//! ```sh
//! latch <scene> <case>    # sets the scene up, runs the case 1,000 times
//! latch all               # every case of every scene
//! ```
//!
//! The scenes, on a 4K view at scale 1.5, each window a group that snaps its corner holding a
//! surface and a subsurface, both with a buffer:
//!
//! - `15`, `150`, `1500`: that many windows drawn, in a grid;
//! - `strip`: 10,000 windows on one ordered strip, about 15 drawn.
//!
//! The cases, each a batch (or none) then a latch and the list returned:
//!
//! - `unchanged`: nothing changed;
//! - `commit`: one surface commits new content into its buffer;
//! - `camera`: the camera moves, every drawn node damaged;
//! - `open-close`: a window closes and another opens in its place, its slots reused;
//! - `column`: three windows, a column, resized in one batch, with new buffers;
//! - `overlap`: every window stacked opaque on the same place, the bottom one committing;
//! - `return`: one surface commits a new buffer, which returning the last list releases.
//!
//! It prints, for each case, what its last latch gave: never a time.

#[cfg(not(test))]
use std::process::ExitCode;

use yuna_scene::{
    Axis, Batch, BufferSize, Effects, Latch, NewBuffer, NodeId, Owner, RenderList, Scene, SceneId,
    ViewConfig, ViewId, ZOrder,
};
use yuna_types::{BufferId, BufferRect, ClientId, FrameId, Point, Rect, Scale, Size, Transform};

/// The scenes, as the command line names them.
pub const SCENES: [&str; 4] = ["15", "150", "1500", "strip"];
/// The cases, as the command line names them.
pub const CASES: [&str; 7] = [
    "unchanged",
    "commit",
    "camera",
    "open-close",
    "column",
    "overlap",
    "return",
];
/// How many times a case runs.
#[cfg(not(test))]
const REPEATS: u32 = 1_000;

/// The view: a 4K output at scale 1.5, 2,560 by 1,440 logical units.
const WIDTH: u32 = 3_840;
const HEIGHT: u32 = 2_160;
const SCALE_120THS: u16 = 180;
/// Windows on the strip, and how wide each is: about 15 fit the view.
const STRIP_WINDOWS: usize = 10_000;
const STRIP_WINDOW_WIDTH: f64 = 170.0;
/// Windows a client holds at most here, three nodes each, within its 4,096 nodes.
const WINDOWS_PER_CLIENT: usize = 1_000;
/// The windows the `overlap` case stacks, at most.
const OVERLAPPING: usize = 1_500;

/// One window: its group, its surface, its place and its surface's content generation. Its
/// subsurface is left as it opened.
#[derive(Debug, Clone)]
struct Window {
    group: NodeId,
    surface: NodeId,
    place: Rect,
    generation: u64,
}

/// A scene set up for the cases, and the caller's buffers.
pub struct Bench {
    scene: Scene,
    view: ViewId,
    batch: Batch,
    effects: Effects,
    /// The group the camera moves: the workspace's, or the strip.
    camera: NodeId,
    camera_at: f64,
    /// The group the windows hang from.
    holder: NodeId,
    windows: Vec<Window>,
    /// The windows drawn: the ones the cases change.
    drawn: Vec<usize>,
    next_buffer: u64,
    frame: u64,
    /// The lists out, oldest first: the view's frames in flight less one between two latches.
    out: Vec<RenderList>,
    frames_in_flight: u8,
    /// Whether the last latch gave a list.
    latched: bool,
    turns: u64,
    overlapped: bool,
    /// What the last latch gave, for the report.
    last: String,
}

impl Bench {
    /// Sets `scene` up with a view of `frames_in_flight` frames in flight, 1 or 2, and draws its
    /// first frame. With two, a list stays out between two cases' latches, so that each latch
    /// fills the view's other list while one is out.
    pub fn new(scene: &str, frames_in_flight: u8) -> Option<Bench> {
        let (count, strip) = match scene {
            "15" => (15, false),
            "150" => (150, false),
            "1500" => (1_500, false),
            "strip" => (STRIP_WINDOWS, true),
            _ => return None,
        };
        let mut bench = Bench::empty(frames_in_flight);
        let workspace = bench.camera;
        if strip {
            let strip = bench.scene.new_node_id(Owner::Yuna);
            bench
                .batch
                .create_group(strip, Some(workspace), ZOrder::Top);
            bench.batch.set_axis(strip, Some(Axis::Horizontal));
            bench.batch.set_size(
                strip,
                Size {
                    w: STRIP_WINDOW_WIDTH * STRIP_WINDOWS as f64,
                    h: 1_440.0,
                },
            );
            bench.camera = strip;
            bench.holder = strip;
        }
        let (columns, rows, width, height) = match count {
            15 => (5, 3, 500.0, 470.0),
            150 => (15, 10, 165.0, 140.0),
            1_500 => (50, 30, 50.0, 46.0),
            _ => (STRIP_WINDOWS, 1, STRIP_WINDOW_WIDTH, 1_400.0),
        };
        for index in 0..count {
            let (column, row) = (index % columns, index / columns % rows.max(1));
            let place = Rect::new(
                column as f64 * width + 0.5,
                row as f64 * height + 0.25,
                width - 4.0,
                height - 4.0,
            );
            bench.open(index, place);
        }
        bench.apply();
        bench.drawn = (0..count.min(if strip { 15 } else { count })).collect();
        bench.latch();
        bench.give_back();
        Some(bench)
    }

    fn empty(frames_in_flight: u8) -> Bench {
        let mut scene = Scene::new(SceneId(1));
        let mut batch = Batch::new();
        let mut effects = Effects::new();
        let root = scene.new_node_id(Owner::Yuna);
        let workspace = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, Size { w: 1.0e9, h: 1.0e9 });
        batch.create_group(workspace, Some(root), ZOrder::Top);
        batch.set_size(
            workspace,
            Size {
                w: 1.0e9,
                h: 1_440.0,
            },
        );
        scene
            .apply(&batch, &mut effects)
            .unwrap_or_else(|refusal| panic!("the root applies: {refusal:?}"));
        batch.clear();
        let view = scene
            .add_view(ViewConfig {
                root,
                origin: Point { x: 0.0, y: 0.0 },
                scale: Scale::from_120ths(SCALE_120THS).unwrap_or(Scale::ONE),
                transform: Transform::Normal,
                width: WIDTH,
                height: HEIGHT,
                frames_in_flight,
                steps: yuna_colour::steps::FinalSteps::NONE,
                target: yuna_colour::steps::BlendTarget::new(
                    yuna_colour::description::NamedPrimaries::Srgb.chromaticities(),
                    yuna_colour::steps::BlendFormat::Unorm8,
                    8,
                )
                .unwrap_or_else(|| panic!("an sRGB target")),
            })
            .unwrap_or_else(|refusal| panic!("a view: {refusal:?}"));
        Bench {
            scene,
            view,
            batch,
            effects,
            camera: workspace,
            camera_at: 0.0,
            holder: workspace,
            windows: Vec::new(),
            drawn: Vec::new(),
            next_buffer: 1,
            frame: 0,
            out: Vec::with_capacity(usize::from(frames_in_flight)),
            frames_in_flight,
            latched: false,
            turns: 0,
            overlapped: false,
            last: String::new(),
        }
    }

    fn new_buffer(&mut self, width: f64, height: f64) -> NewBuffer {
        let scale = f64::from(SCALE_120THS) / 120.0;
        self.next_buffer += 1;
        NewBuffer {
            id: BufferId(self.next_buffer),
            size: BufferSize {
                width: ((width * scale).ceil() as u32).max(1),
                height: ((height * scale).ceil() as u32).max(1),
            },
        }
    }

    /// Writes into the batch the window `index` opening at `place`.
    fn open(&mut self, index: usize, place: Rect) {
        let client = ClientId((index / WINDOWS_PER_CLIENT) as u64 + 1);
        let owner = Owner::Client(client);
        let group = self.scene.new_node_id(owner);
        let surface = self.scene.new_node_id(owner);
        let subsurface = self.scene.new_node_id(owner);
        let batch = &mut self.batch;
        batch.create_group(group, Some(self.holder), ZOrder::Top);
        batch.set_snaps_corner(group, true);
        batch.set_position(
            group,
            Point {
                x: place.x,
                y: place.y,
            },
        );
        batch.set_size(group, place.size());
        batch.create_surface(surface, Some(group), ZOrder::Top);
        batch.set_size(surface, place.size());
        batch.set_opaque_region(surface, &[Rect::new(0.0, 0.0, place.w, place.h)]);
        batch.create_surface(subsurface, Some(group), ZOrder::Top);
        batch.set_position(subsurface, Point { x: 8.0, y: 8.0 });
        let sub = Size {
            w: 37.0_f64.min(place.w),
            h: 20.0_f64.min(place.h),
        };
        batch.set_size(subsurface, sub);
        let buffer = self.new_buffer(place.w, place.h);
        let sub_buffer = self.new_buffer(sub.w, sub.h);
        self.batch.set_buffer(surface, Some(buffer), 1, &[]);
        self.batch.set_buffer(subsurface, Some(sub_buffer), 1, &[]);
        let window = Window {
            group,
            surface,
            place,
            generation: 1,
        };
        match self.windows.get_mut(index) {
            Some(held) => *held = window,
            None => self.windows.push(window),
        }
    }

    fn apply(&mut self) {
        if let Err(refusal) = self.scene.apply(&self.batch, &mut self.effects) {
            panic!("a case's batch was refused: {refusal:?}");
        }
        self.batch.clear();
    }

    /// Writes and applies the batch of one run of `case`, if it has one.
    pub fn change(&mut self, case: &str) {
        self.turns += 1;
        let turn = self.turns;
        let Some(&first) = self.drawn.first() else {
            return;
        };
        match case {
            "commit" => {
                let window = &mut self.windows[first];
                window.generation += 1;
                let damage = [BufferRect {
                    x: (turn % 7) as u32 * 4,
                    y: 2,
                    width: 30,
                    height: 12,
                }];
                self.batch
                    .damage_surface(window.surface, window.generation, &damage);
            }
            "camera" => {
                self.camera_at = if turn.is_multiple_of(2) { 0.0 } else { -37.25 };
                self.batch.set_position(
                    self.camera,
                    Point {
                        x: self.camera_at,
                        y: 0.0,
                    },
                );
            }
            "open-close" => {
                let index = self.drawn[(turn as usize) % self.drawn.len()];
                let window = self.windows[index].clone();
                self.batch.destroy(window.group);
                self.open(index, window.place);
            }
            "column" => {
                let grow = if turn.is_multiple_of(2) { 1.0 } else { 0.9 };
                let column: Vec<usize> = self.drawn.iter().take(3).copied().collect();
                for index in column {
                    let window = self.windows[index].clone();
                    let size = Size {
                        w: window.place.w,
                        h: (window.place.h * grow).floor(),
                    };
                    let buffer = self.new_buffer(size.w, size.h);
                    let window = &mut self.windows[index];
                    window.generation += 1;
                    self.batch.set_size(window.group, size);
                    self.batch.set_size(window.surface, size);
                    self.batch
                        .set_opaque_region(window.surface, &[Rect::new(0.0, 0.0, size.w, size.h)]);
                    self.batch
                        .set_buffer(window.surface, Some(buffer), window.generation, &[]);
                }
            }
            "overlap" => {
                if !self.overlapped {
                    // Up to 1,500 windows stacked on one place, each opaque.
                    self.overlapped = true;
                    let place = Point { x: 40.25, y: 30.5 };
                    for window in self.windows.iter().take(OVERLAPPING) {
                        self.batch.set_position(window.group, place);
                    }
                }
                // The bottom window commits: the windows above hide its change.
                let window = &mut self.windows[0];
                window.generation += 1;
                let damage = [BufferRect {
                    x: 10,
                    y: 10,
                    width: 20,
                    height: 20,
                }];
                self.batch
                    .damage_surface(window.surface, window.generation, &damage);
            }
            "return" => {
                let window = self.windows[first].clone();
                let buffer = self.new_buffer(window.place.w, window.place.h);
                let window = &mut self.windows[first];
                window.generation += 1;
                let damage = [BufferRect {
                    x: 0,
                    y: 0,
                    width: 64,
                    height: 64,
                }];
                self.batch
                    .set_buffer(window.surface, Some(buffer), window.generation, &damage);
            }
            _ => {}
        }
        if !self.batch.is_empty() {
            self.apply();
        }
    }

    /// Latches the view, keeping the list it gave.
    pub fn latch(&mut self) {
        self.frame += 1;
        self.latched = false;
        match self
            .scene
            .latch(self.view, FrameId(self.frame), &mut self.effects)
        {
            Ok(Latch::List(list)) => {
                // Within the capacity made for the frames in flight: no allocation.
                self.out.push(list);
                self.latched = true;
            }
            Ok(Latch::Unchanged) => {}
            Ok(Latch::Busy) => panic!("the view's lists were not returned"),
            Err(unknown) => panic!("the view is gone: {unknown:?}"),
        }
    }

    /// Whether the last latch gave a list, rather than nothing changed.
    pub fn latched(&self) -> bool {
        self.latched
    }

    /// Returns the oldest list out, if the view's frames in flight are all out: what the GPU
    /// finished first.
    pub fn give_back(&mut self) {
        if self.out.len() >= usize::from(self.frames_in_flight) && !self.out.is_empty() {
            let list = self.out.remove(0);
            self.scene.return_list(list, &mut self.effects);
        }
    }

    /// Runs `case` once: its batch, the latch, the list returned.
    pub fn run_once(&mut self, case: &str) {
        self.change(case);
        self.latch();
        self.last = self.describe();
        self.give_back();
    }

    fn describe(&self) -> String {
        match self.out.last().filter(|_| self.latched) {
            None => "nothing changed".to_owned(),
            Some(list) => {
                let damaged = list
                    .entries()
                    .iter()
                    .filter(|entry| entry.damage.is_some())
                    .count();
                let rects = match list.damage(1) {
                    yuna_scene::Damage::Rects(rects) => rects.len(),
                    yuna_scene::Damage::Whole => 0,
                };
                format!(
                    "{} entries, {damaged} damaged, {rects} rectangles of damage",
                    list.entries().len()
                )
            }
        }
    }
}

// The allocation test includes this file as a module and drives `Bench` itself: the command
// line is the example's alone.
#[cfg(not(test))]
fn run(scene: &str, case: &str) -> bool {
    let Some(mut bench) = Bench::new(scene, 1) else {
        eprintln!("no scene {scene}: {}", SCENES.join(", "));
        return false;
    };
    if !CASES.contains(&case) {
        eprintln!("no case {case}: {}", CASES.join(", "));
        return false;
    }
    for _ in 0..REPEATS {
        bench.run_once(case);
    }
    println!("{scene} {case}: {REPEATS} runs; the last: {}", bench.last);
    true
}

#[cfg(not(test))]
fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ran = match arguments.as_slice() {
        ["all"] => SCENES
            .iter()
            .all(|scene| CASES.iter().all(|case| run(scene, case))),
        [scene, case] => run(scene, case),
        _ => {
            eprintln!("usage: latch <scene> <case> | latch all");
            eprintln!("scenes: {}", SCENES.join(", "));
            eprintln!("cases: {}", CASES.join(", "));
            false
        }
    };
    if ran {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
