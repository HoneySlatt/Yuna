//! The latch's cases of ADR-0189, for the parity script (`yuna-bench parity`,
//! [ADR-0142](../../../docs/adr/0142-parity-a-pinned-baseline-figures-in-classes-three-verdicts.md),
//! [ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)):
//! each sets a scene up, warms it, then runs one case a fixed number of times, timed by nothing,
//! so that callgrind counts the latch's instructions and DHAT its allocations, which the
//! machine's load does not move.
//!
//! ```sh
//! latch --list               # the cases, one a line: <scene>/<case>
//! latch <case> <repeats>     # sets the scene up, warms it, runs the case <repeats> times
//! latch --time <rounds>      # times every case, interleaved, on the owner's go (below)
//! ```
//!
//! The scenes, on a 4K view at scale 1.5 with two frames in flight, each window a group that
//! snaps its corner holding a root surface, its geometry 3 by 2 units into it, and a subsurface,
//! both with a buffer:
//!
//! - `grid-15`, `grid-150`, `grid-1500`: that many windows drawn, in a grid;
//! - `strip-10000`: 10,000 windows on one ordered strip, about 15 drawn;
//! - `rounded-15`, `rounded-1500`: the grids, each window rounded at 12 units, its subsurface over
//!   one of its corners, so drawn apart (ADR-0217). Run by name or timed, they are not listed: the
//!   parity script's baseline has none.
//!
//! The cases, each a batch (or none) then a latch and the oldest list out returned:
//!
//! - `unchanged`: nothing changed;
//! - `commit`: one surface commits new content into its buffer;
//! - `camera`: the camera moves, every drawn node damaged;
//! - `open-close`: a window closes and another opens in its place, its slots reused;
//! - `column`: three windows, a column, resized in one batch, with new buffers;
//! - `overlap`: up to 1,500 windows stacked opaque on the same place, the bottom one committing;
//! - `return`: one surface commits a new buffer, which returning the last list releases.
//!
//! Each repeat calls [`uncounted`], which feeds the digest, then [`allocations_uncounted`], which
//! writes and applies the case's batch, then latches the view and returns its oldest list out.
//! The parity script finds both functions by their names. It counts nothing that runs inside
//! `uncounted`: callgrind toggles its collection off on entering it, and DHAT's blocks allocated
//! under it are left out. It counts the instructions of `allocations_uncounted`, but not its
//! allocations: applying a batch may allocate (a new node, a new group's children), and
//! ADR-0189's first check is on the latch. So a repeat's instructions are the whole case, the
//! batch written and applied, the latch and the list's return; its allocations are the latch's
//! and the return's. A case's setup, its warm-up included, is the same whatever the repeats, so
//! that the difference between two runs of `n` and `2n` repeats is `n` repeats.
//!
//! Each run prints `digest <16 hexadecimal digits>`, an FNV-1a hash of what each latch gave (its
//! entries, its damage for each buffer age) and of the buffers each return released: two builds
//! whose digests differ did not do the same work, and their counts are not compared. Nothing
//! timed is printed. Its output, its arguments and the names `uncounted` and
//! `allocations_uncounted` are the parity script's contract with this program.
//!
//! `--time <rounds>` is ADR-0189's timed run, which the parity script never runs: it sets every
//! case up and warms it, then runs `<rounds>` rounds, each a repeat of every case, one case after
//! another, each round starting one case further on, so that a burst of load falls on every case
//! alike. It times each repeat's latch alone, the figure ADR-0133's 417 µs at 1,500 drawn windows
//! bounds, and the whole repeat, its batch written and applied and its list returned. It prints,
//! for each case, the median, the 99th percentile and the longest of both, in microseconds, then
//! what the machine's other programs used meanwhile, read each second by `yuna_bench::machine`,
//! and whether that disturbed the run. Build it for release, and run it alone among measurements,
//! on an idle machine:
//!
//! ```sh
//! nix develop -c cargo build --release -p yuna-scene --example latch
//! nix develop -c target/release/examples/latch --time 2000
//! ```

#[cfg(not(test))]
use std::process::ExitCode;

use yuna_scene::{
    Axis, Batch, BufferSize, Effects, Latch, NewBuffer, NodeId, Owner, Placement, RenderList,
    Scene, SceneId, ViewConfig, ViewId, ZOrder,
};
use yuna_types::{BufferId, BufferRect, ClientId, FrameId, Point, Rect, Scale, Size, Transform};

/// Where a window's geometry lies in its root surface, and what its shadow adds to its size: 3 by
/// 2 units around it, a toolkit's shadow, so that the root surface is placed at an offset.
const SHADOW_AT: Point = Point { x: 3.0, y: 2.0 };
const SHADOW: Size = Size { w: 6.0, h: 4.0 };

/// The scenes, as the cases' names begin.
pub const SCENES: [&str; 4] = ["grid-15", "grid-150", "grid-1500", "strip-10000"];
/// The scenes whose windows are rounded, not listed.
pub const ROUNDED_SCENES: [&str; 2] = ["rounded-15", "rounded-1500"];
/// Their windows' corners, in logical units.
const CORNER_RADIUS: f64 = 12.0;
/// The cases, as the cases' names end.
pub const CASES: [&str; 7] = [
    "unchanged",
    "commit",
    "camera",
    "open-close",
    "column",
    "overlap",
    "return",
];
/// The view's frames in flight on the command line: a list stays out between two latches, as
/// when the GPU reads one frame while the next is latched.
#[cfg(not(test))]
const FRAMES_IN_FLIGHT: u8 = 2;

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
    /// Whether windows open with rounded corners.
    rounded: bool,
}

impl Bench {
    /// Sets `scene` up with a view of `frames_in_flight` frames in flight, 1 or 2, and draws its
    /// first frame. With two, a list stays out between two cases' latches, so that each latch
    /// fills the view's other list while one is out.
    pub fn new(scene: &str, frames_in_flight: u8) -> Option<Bench> {
        let (count, strip) = match scene {
            "grid-15" | "rounded-15" => (15, false),
            "grid-150" => (150, false),
            "grid-1500" | "rounded-1500" => (1_500, false),
            "strip-10000" => (STRIP_WINDOWS, true),
            _ => return None,
        };
        let mut bench = Bench::empty(frames_in_flight);
        bench.rounded = ROUNDED_SCENES.contains(&scene);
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
                target: yuna_colour::steps::BlendTarget::sdr(
                    yuna_colour::steps::BlendFormat::Unorm8,
                ),
                filter: yuna_scene::Filter::OUTPUT,
                copies: None,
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
            rounded: false,
        }
    }

    fn new_buffer(&mut self, width: f64, height: f64) -> NewBuffer {
        let scale = f64::from(SCALE_120THS) / 120.0;
        self.next_buffer += 1;
        let size = BufferSize {
            width: ((width * scale).ceil() as u32).max(1),
            height: ((height * scale).ceil() as u32).max(1),
        };
        NewBuffer {
            id: BufferId(self.next_buffer),
            size,
            bytes: 4 * u64::from(size.width) * u64::from(size.height),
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
        if self.rounded {
            batch.set_corner_radius(group, CORNER_RADIUS);
        }
        // The window's root surface, with a toolkit's shadow around its geometry (ADR-0187):
        // placed from the window's corner less its offset rounded up, as a real window's is.
        batch.create_surface(surface, Some(group), ZOrder::Top);
        batch.set_placement(surface, Placement::Root);
        batch.set_position(
            surface,
            Point {
                x: -SHADOW_AT.x,
                y: -SHADOW_AT.y,
            },
        );
        batch.set_size(
            surface,
            Size {
                w: place.w + SHADOW.w,
                h: place.h + SHADOW.h,
            },
        );
        batch.set_opaque_region(
            surface,
            &[Rect::new(SHADOW_AT.x, SHADOW_AT.y, place.w, place.h)],
        );
        batch.create_surface(subsurface, Some(group), ZOrder::Top);
        batch.set_position(subsurface, Point { x: 5.0, y: 6.0 });
        let sub = Size {
            w: 37.0_f64.min(place.w),
            h: 20.0_f64.min(place.h),
        };
        batch.set_size(subsurface, sub);
        let buffer = self.new_buffer(place.w + SHADOW.w, place.h + SHADOW.h);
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
                    let buffer = self.new_buffer(size.w + SHADOW.w, size.h + SHADOW.h);
                    let window = &mut self.windows[index];
                    window.generation += 1;
                    self.batch.set_size(window.group, size);
                    self.batch.set_size(
                        window.surface,
                        Size {
                            w: size.w + SHADOW.w,
                            h: size.h + SHADOW.h,
                        },
                    );
                    self.batch.set_opaque_region(
                        window.surface,
                        &[Rect::new(SHADOW_AT.x, SHADOW_AT.y, size.w, size.h)],
                    );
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
        self.give_back();
    }
}

// The allocation test includes this file as a module and drives `Bench` itself: the command
// line, the digest and `uncounted` are the example's alone.

/// The latches a case runs before its repeats: past the buffer ages, whose damage a list holds,
/// and the upload history's bound, whose steps it copies, for each list the view takes in turn.
#[cfg(not(test))]
fn warm_latches() -> usize {
    (yuna_scene::BUFFER_AGES.max(yuna_scene::UPLOAD_HISTORY) + 1) * usize::from(FRAMES_IN_FLIGHT)
}

/// The name of every case of `scenes`: `<scene>/<case>`.
#[cfg(not(test))]
fn cases(scenes: &[&str]) -> impl Iterator<Item = String> {
    scenes
        .iter()
        .flat_map(|scene| CASES.iter().map(move |case| format!("{scene}/{case}")))
}

/// FNV-1a, 64 bits, fed with what the latches gave and the returns released.
#[cfg(not(test))]
struct Digest(u64);

#[cfg(not(test))]
impl Digest {
    fn feed(&mut self, value: u64) {
        for byte in value.to_le_bytes() {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Feeds what `bench`'s last latch gave, and what the call before this one released: the
    /// last list's entries and its damage for each buffer age, or that nothing changed.
    fn feed_latch(&mut self, bench: &Bench) {
        for buffer in bench.effects.released() {
            self.feed(buffer.0);
        }
        let Some(list) = bench.out.last().filter(|_| bench.latched) else {
            self.feed(u64::MAX);
            return;
        };
        self.feed(list.entries().len() as u64);
        for age in 1..=yuna_scene::BUFFER_AGES {
            match list.damage(age) {
                yuna_scene::Damage::Whole => self.feed(u64::MAX - 1),
                yuna_scene::Damage::Rects(rects) => {
                    self.feed(rects.len() as u64);
                    for rect in rects {
                        for side in [rect.x, rect.y, rect.width, rect.height] {
                            self.feed(u64::from(side));
                        }
                    }
                }
            }
        }
    }
}

/// What a repeat does that the parity script counts with neither tool, found by this function's
/// name: the digest fed with the last latch. Never inlined, so that callgrind sees it enter and
/// leave.
#[cfg(not(test))]
#[inline(never)]
fn uncounted(bench: &Bench, digest: &mut Digest) {
    digest.feed_latch(bench);
    // Something after the digest, so that it is never a tail call.
    std::hint::black_box(());
}

/// What a repeat does whose instructions the parity script counts and whose allocations it does
/// not, found by this function's name: `case`'s batch written and applied. Never inlined, so that
/// DHAT's stacks show it.
#[cfg(not(test))]
#[inline(never)]
fn allocations_uncounted(bench: &mut Bench, case: &str) {
    bench.change(case);
    // Something after the batch, so that it is never a tail call: one would leave this
    // function's frame before the batch runs, and DHAT's stacks would not show it.
    std::hint::black_box(());
}

/// The times of one case's repeats, in nanoseconds: its latch alone, and the whole repeat.
#[cfg(not(test))]
#[derive(Default)]
struct Times {
    latch: Vec<u64>,
    whole: Vec<u64>,
}

/// The median, the 99th percentile and the longest of `times`, in microseconds, as a table's
/// cells; sorts `times`.
#[cfg(not(test))]
fn spread(times: &mut [u64]) -> String {
    times.sort_unstable();
    let at = |fraction: f64| {
        let index = ((times.len() - 1) as f64 * fraction).round() as usize;
        times[index] as f64 / 1_000.0
    };
    format!("{:.1} | {:.1} | {:.1}", at(0.5), at(0.99), at(1.0))
}

/// Times every case `rounds` times, interleaved, and prints each one's spread and the machine's
/// load meanwhile (`--time`).
#[cfg(not(test))]
fn time(rounds: usize) {
    use std::time::Instant;
    use yuna_bench::{machine::MachineWatch, sandbox::RENDER_NODE};

    let names: Vec<String> = cases(&SCENES).chain(cases(&ROUNDED_SCENES)).collect();
    let mut benches: Vec<(Bench, &str)> = names
        .iter()
        .map(|name| {
            let (scene, case) = name.split_once('/').expect("a case's name holds its scene");
            let mut bench = Bench::new(scene, FRAMES_IN_FLIGHT).expect("every scene is known");
            for _ in 0..warm_latches() {
                bench.run_once(case);
            }
            (bench, case)
        })
        .collect();
    let mut times: Vec<Times> = names.iter().map(|_| Times::default()).collect();
    let watch = MachineWatch::start(RENDER_NODE);
    let started = Instant::now();
    for round in 0..rounds {
        for offset in 0..benches.len() {
            let index = (round + offset) % benches.len();
            let (bench, case) = &mut benches[index];
            let start = Instant::now();
            bench.change(case);
            let latch_start = Instant::now();
            bench.latch();
            let latch_end = Instant::now();
            bench.give_back();
            let end = Instant::now();
            let nanoseconds =
                |d: std::time::Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
            times[index]
                .latch
                .push(nanoseconds(latch_end - latch_start));
            times[index].whole.push(nanoseconds(end - start));
        }
    }
    let took = started.elapsed();
    let load = watch.finish();
    println!(
        "{rounds} rounds of {} cases in {:.1} s, interleaved",
        names.len(),
        took.as_secs_f64()
    );
    println!();
    println!("| Case | Latch: median | 99th | longest | Whole: median | 99th | longest |");
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for (name, times) in names.iter().zip(&mut times) {
        println!(
            "| {name} | {} | {} |",
            spread(&mut times.latch),
            spread(&mut times.whole)
        );
    }
    println!();
    let cores = |cores: Option<f64>| cores.map_or("?".to_owned(), |c| format!("{c:.2}"));
    println!(
        "Other programs: {} cores on average, {} at most; this measure: {:.2} cores: {}",
        cores(load.others_cpu_cores_mean),
        cores(load.others_cpu_cores_max),
        load.bench_cpu_cores_mean,
        match load.disturbed {
            Some(true) => "disturbed",
            Some(false) => "quiet",
            None => "unknown",
        }
    );
}

/// Runs the case named `name`, `<scene>/<case>`, `repeats` times on its warm scene; its digest,
/// or none for no such case.
#[cfg(not(test))]
fn run(name: &str, repeats: u64) -> Option<u64> {
    let (scene, case) = name.split_once('/')?;
    if !CASES.contains(&case) {
        return None;
    }
    let mut bench = Bench::new(scene, FRAMES_IN_FLIGHT)?;
    for _ in 0..warm_latches() {
        bench.run_once(case);
    }
    let mut digest = Digest(0xcbf2_9ce4_8422_2325);
    for _ in 0..repeats {
        uncounted(&bench, &mut digest);
        allocations_uncounted(&mut bench, case);
        bench.latch();
        bench.give_back();
    }
    digest.feed_latch(&bench);
    Some(digest.0)
}

#[cfg(not(test))]
fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match &arguments[..] {
        [flag, rounds] if flag == "--time" => match rounds.parse::<usize>() {
            Ok(rounds) if rounds > 0 => {
                time(rounds);
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("latch: <rounds> is a whole number above 0");
                ExitCode::from(2)
            }
        },
        [list] if list == "--list" => {
            for case in cases(&SCENES) {
                println!("{case}");
            }
            ExitCode::SUCCESS
        }
        [case, repeats] => match repeats.parse::<u64>() {
            Ok(repeats) => match run(case, repeats) {
                Some(digest) => {
                    println!("digest {digest:016x}");
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("latch: no case {case:?}; see --list");
                    ExitCode::from(2)
                }
            },
            Err(_) => {
                eprintln!("latch: <repeats> is a whole number");
                ExitCode::from(2)
            }
        },
        _ => {
            eprintln!("usage: latch --list | latch <case> <repeats> | latch --time <rounds>");
            ExitCode::from(2)
        }
    }
}
