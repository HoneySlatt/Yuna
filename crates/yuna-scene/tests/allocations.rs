//! A warm latch allocates nothing
//! ([ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)):
//! every case of the `latch` example, on every scene, run enough times to warm up, then twice with
//! the allocations of its latch, and of its list's return, counted. Each runs with one frame in
//! flight, and with two: then a list stays out while the next latch fills the view's other list,
//! and the lists take turns, so that both are warm and each is counted. A list's storage is warm
//! once it was latched past the buffer ages, whose damage it holds.
//!
//! The count comes from a global allocator that counts while the checks turn it on: a test binary
//! of its own with no test harness (`Cargo.toml`), its checks run in turn on its one thread, so
//! that no other thread allocates while it counts, and an allocator of this binary alone, never of
//! the crate's. The batch each case applies is not counted: applying may allocate (a new node, a
//! new group's children); the binary prints what it took. A batch of hundreds of commits, warm,
//! allocates nothing either.
//!
//! Nor does a warm latch of the views a session adds to its output's: a capture that blanks a
//! window never captured and leaves the cursors out, a capture that copies the output, and a view
//! rooted at a window, while the lock comes and goes, with one frame in flight and with two. The
//! output shows, besides its windows, a snapshot of one and a preview of the one that commits; one
//! window with a subsurface over it is rounded and fades in and out, a group its lists name, drawn
//! apart, and at times no longer do.

#![expect(
    unsafe_code,
    reason = "a counting global allocator implements `GlobalAlloc`, an unsafe trait, by calling the system's"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[path = "../examples/latch.rs"]
mod latch;

/// The system's allocator, counting the allocations made while counting is on. The binary runs
/// with no test harness, its checks in turn on its one thread, so that no other thread's
/// allocations are counted.
struct Counting;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

fn count_one() {
    if COUNTING.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: every method hands its arguments unchanged to the system allocator, which upholds
// `GlobalAlloc`'s contract; counting touches no memory the allocator hands out.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_one();
        // SAFETY: the caller's layout, as `GlobalAlloc::alloc` received it.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: a block this allocator, that is the system's, gave with this layout.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The allocations made while `work` runs.
fn allocations_of(work: impl FnOnce()) -> u64 {
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    work();
    COUNTING.store(false, Ordering::Relaxed);
    ALLOCATIONS.load(Ordering::Relaxed) - before
}

/// Runs the counted checks; a failed one panics, which fails the test binary.
fn main() {
    a_warm_latch_allocates_nothing_in_any_case_of_the_example();
    steady_large_batches_allocate_nothing_once_warm();
    captures_a_windows_view_and_the_lock_allocate_nothing_once_warm();
    println!("a warm latch and warm batches allocate nothing");
}

fn a_warm_latch_allocates_nothing_in_any_case_of_the_example() {
    // The counter counts: one box is one allocation.
    let boxed = allocations_of(|| drop(std::hint::black_box(Box::new(7u64))));
    assert_eq!(boxed, 1);
    let mut allocating = Vec::new();
    let mut unmeasured = Vec::new();
    for frames_in_flight in [1, 2] {
        for scene in latch::SCENES.into_iter().chain(latch::ROUNDED_SCENES) {
            for case in latch::CASES {
                // A scene of its own for each case: `overlap` stacks every window on one place,
                // which would hide the next case's change.
                let mut bench =
                    latch::Bench::new(scene, frames_in_flight).expect("the example's scene");
                // Warm: each list the view takes in turn latched past the buffer ages, whose
                // damage a list holds, and the upload history's bound, whose steps it copies; and
                // past the two records a view swaps.
                let warm = yuna_scene::BUFFER_AGES.max(yuna_scene::UPLOAD_HISTORY) + 1;
                for _ in 0..warm * usize::from(frames_in_flight) {
                    bench.run_once(case);
                }
                // Twice, so that with two frames in flight each list is counted: every case
                // whose change shows latches a list both times, the lists taken in turn.
                for turn in 0..2 {
                    let applying = allocations_of(|| bench.change(case));
                    let latching = allocations_of(|| bench.latch());
                    // Under a stack of rounded windows, the change shows at a corner.
                    let hidden = case == "overlap" && latch::SCENES.contains(&scene);
                    let shows = case != "unchanged" && !hidden;
                    if bench.latched() != shows {
                        unmeasured.push(format!(
                            "{frames_in_flight} in flight, {scene} {case}, turn {turn}: latched \
                             {}",
                            bench.latched()
                        ));
                    }
                    let returning = allocations_of(|| bench.give_back());
                    eprintln!(
                        "{frames_in_flight} in flight, {scene} {case}, turn {turn}: applying \
                         {applying}, latching {latching}, returning {returning}"
                    );
                    if latching != 0 || returning != 0 {
                        allocating.push(format!(
                            "{frames_in_flight} in flight, {scene} {case}, turn {turn}: \
                             {latching} in the latch, {returning} in the return"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        unmeasured.is_empty(),
        "a case did not latch as its change says: {unmeasured:?}"
    );
    assert!(
        allocating.is_empty(),
        "warm latches allocated: {allocating:?}"
    );
}

/// A batch may allocate, but the same batch again, warm, need not: 300 surfaces committing in
/// each batch, past the check map's capacity kept for any batch, then one far larger batch and
/// back, reuse what they made.
fn steady_large_batches_allocate_nothing_once_warm() {
    use yuna_scene::{Batch, BufferSize, Effects, NewBuffer, Owner, Scene, SceneId, ZOrder};
    use yuna_types::{BufferId, BufferRect, ClientId, Point, Size};

    let mut scene = Scene::new(SceneId(1));
    let mut batch = Batch::new();
    let mut effects = Effects::new();
    let root = scene.new_node_id(Owner::Yuna);
    batch.create_group(root, None, ZOrder::Top);
    batch.set_size(root, Size { w: 1e4, h: 1e4 });
    let mut surfaces = Vec::new();
    for index in 0..3_000_u64 {
        let surface = scene.new_node_id(Owner::Client(ClientId(index / 1_000 + 1)));
        batch.create_surface(surface, Some(root), ZOrder::Top);
        batch.set_position(
            surface,
            Point {
                x: (index % 100) as f64 * 4.0,
                y: (index / 100) as f64 * 4.0,
            },
        );
        batch.set_size(surface, Size { w: 4.0, h: 4.0 });
        let buffer = NewBuffer {
            id: BufferId(index + 1),
            size: BufferSize {
                width: 4,
                height: 4,
            },
            bytes: 64,
        };
        batch.set_buffer(surface, Some(buffer), 1, &[]);
        surfaces.push(surface);
    }
    scene.apply(&batch, &mut effects).expect("the scene");
    batch.clear();
    let damage = [BufferRect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    }];
    let mut generation = 1;
    let mut commit = |count: usize, scene: &mut Scene, batch: &mut Batch| {
        generation += 1;
        for &surface in &surfaces[..count] {
            batch.damage_surface(surface, generation, &damage);
        }
        let applying = allocations_of(|| {
            scene.apply(batch, &mut effects).expect("a commit");
        });
        batch.clear();
        applying
    };
    // Warm: the batch's vectors, the check's map and the upload histories.
    for _ in 0..yuna_scene::UPLOAD_HISTORY + 2 {
        commit(300, &mut scene, &mut batch);
    }
    let steady: Vec<u64> = (0..4)
        .map(|_| commit(300, &mut scene, &mut batch))
        .collect();
    assert_eq!(steady, [0; 4], "300 commits a batch, warm");
    // One far larger batch, then back to 300: the large map is kept once, then dropped once.
    commit(3_000, &mut scene, &mut batch);
    for _ in 0..yuna_scene::UPLOAD_HISTORY + 2 {
        commit(300, &mut scene, &mut batch);
    }
    let after: Vec<u64> = (0..4)
        .map(|_| commit(300, &mut scene, &mut batch))
        .collect();
    assert_eq!(
        after, [0; 4],
        "300 commits a batch, warm again after a larger one"
    );
}

/// A session's scene as its captures meet it: 30 windows, one never captured, and in front the
/// output's lock group and the cursors' group, Yuna's, both shown while locked. Its views: the
/// output, a capture that blanks and leaves the cursors out, a capture that copies the output,
/// and a view rooted at a window. In front of the windows, a snapshot of one closed since and a
/// preview of the one that commits. One window, with a subsurface over it seen through, fades in and
/// out, its corners rounded part of the time. Each keeps its lists out up to its frames in flight less one.
struct Captured {
    scene: yuna_scene::Scene,
    batch: yuna_scene::Batch,
    effects: yuna_scene::Effects,
    /// The views, and the lists each has out, oldest first.
    views: Vec<(
        yuna_scene::ViewId,
        std::collections::VecDeque<yuna_scene::RenderList>,
    )>,
    frames_in_flight: u8,
    pointer: yuna_scene::NodeId,
    never_captured: yuna_scene::NodeId,
    committing: yuna_scene::NodeId,
    fading: yuna_scene::NodeId,
    generation: u64,
    turn: u64,
    frame: u64,
}

/// What a run of turns latched: lists by view, in the order of [`Captured::views`], the lists
/// that named a frame to copy, and those latched locked.
#[derive(Debug, Default)]
struct Latched {
    lists: [u32; 4],
    /// Entries drawn through the snapshot or the preview.
    through: usize,
    /// Groups named, and those of them drawn apart.
    groups: usize,
    apart: usize,
    copies: u32,
    locked: u32,
}

impl Captured {
    fn new(frames_in_flight: u8) -> Captured {
        use yuna_scene::{
            Batch, BufferSize, Colour, Effects, Filter, NewBuffer, Owner, Scene, SceneId,
            ViewConfig, ZOrder,
        };
        use yuna_types::{BufferId, ClientId, Point, Rect, Scale, Size, Transform};

        let mut scene = Scene::new(SceneId(1));
        let mut batch = Batch::new();
        let mut effects = Effects::new();
        let root = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(
            root,
            Size {
                w: 2_560.0,
                h: 1_440.0,
            },
        );
        let mut windows = Vec::new();
        for index in 0..30_u64 {
            let client = Owner::Client(ClientId(index + 1));
            let group = scene.new_node_id(client);
            batch.create_group(group, Some(root), ZOrder::Top);
            batch.set_snaps_corner(group, true);
            batch.set_position(
                group,
                Point {
                    x: (index % 6) as f64 * 400.0 + 10.3,
                    y: (index / 6) as f64 * 280.0 + 5.7,
                },
            );
            batch.set_size(group, Size { w: 380.0, h: 260.0 });
            let surface = scene.new_node_id(client);
            batch.create_surface(surface, Some(group), ZOrder::Top);
            batch.set_size(surface, Size { w: 380.0, h: 260.0 });
            batch.set_opaque_region(surface, &[Rect::new(0.0, 0.0, 380.0, 260.0)]);
            let buffer = NewBuffer {
                id: BufferId(index + 1),
                size: BufferSize {
                    width: 570,
                    height: 390,
                },
                bytes: 889200,
            };
            batch.set_buffer(surface, Some(buffer), 1, &[]);
            windows.push((group, surface));
        }
        let fading = windows[14].0;
        let subsurface = scene.new_node_id(Owner::Client(ClientId(15)));
        batch.create_surface(subsurface, Some(fading), ZOrder::Top);
        batch.set_size(subsurface, Size { w: 380.0, h: 60.0 });
        let buffer = NewBuffer {
            id: BufferId(998),
            size: BufferSize {
                width: 570,
                height: 90,
            },
            bytes: 205_200,
        };
        batch.set_buffer(subsurface, Some(buffer), 1, &[]);
        let never_captured = windows[3].0;
        batch.set_never_captured(never_captured, true);
        scene.set_snapshot_budget(yuna_scene::snapshot_budget(3_840 * 2_160));
        for (index, x) in [(7, 100.0), (5, 900.0)] {
            let node = scene.new_node_id(Owner::Yuna);
            let window = windows[index].0;
            if index == 7 {
                batch.create_snapshot(node, Some(root), ZOrder::Top, window);
                batch.destroy(window);
            } else {
                batch.create_preview(node, Some(root), ZOrder::Top, window);
            }
            batch.set_position(node, Point { x, y: 700.0 });
            batch.set_size(node, Size { w: 500.0, h: 300.0 });
        }
        let lock = scene.new_node_id(Owner::Yuna);
        batch.create_group(lock, Some(root), ZOrder::Top);
        batch.set_size(
            lock,
            Size {
                w: 2_560.0,
                h: 1_440.0,
            },
        );
        batch.set_shown_locked(lock, true);
        let locker = scene.new_node_id(Owner::Yuna);
        batch.create_fill(locker, Some(lock), ZOrder::Top);
        batch.set_size(locker, Size { w: 200.0, h: 200.0 });
        batch.set_colour(
            locker,
            Colour {
                red: 0.1,
                green: 0.1,
                blue: 0.2,
                alpha: 1.0,
            },
        );
        batch.set_opaque_region(locker, &[Rect::new(0.0, 0.0, 200.0, 200.0)]);
        let cursors = scene.new_node_id(Owner::Yuna);
        batch.create_group(cursors, Some(root), ZOrder::Top);
        batch.set_size(
            cursors,
            Size {
                w: 2_560.0,
                h: 1_440.0,
            },
        );
        batch.set_shown_locked(cursors, true);
        batch.set_cursor(cursors, true);
        let pointer = scene.new_node_id(Owner::Yuna);
        batch.create_surface(pointer, Some(cursors), ZOrder::Top);
        batch.set_size(pointer, Size { w: 24.0, h: 24.0 });
        let pointer_buffer = NewBuffer {
            id: BufferId(999),
            size: BufferSize {
                width: 36,
                height: 36,
            },
            bytes: 5184,
        };
        batch.set_buffer(pointer, Some(pointer_buffer), 1, &[]);
        scene.apply(&batch, &mut effects).expect("the session");
        batch.clear();

        let config = |root| ViewConfig {
            root,
            origin: Point { x: 0.0, y: 0.0 },
            scale: Scale::from_120ths(180).expect("scale 1.5"),
            transform: Transform::Normal,
            width: 3_840,
            height: 2_160,
            frames_in_flight,
            steps: yuna_colour::steps::FinalSteps::NONE,
            target: yuna_colour::steps::BlendTarget::sdr(yuna_colour::steps::BlendFormat::Unorm8),
            filter: Filter::OUTPUT,
            copies: None,
        };
        let output = scene.add_view(config(root)).expect("the output");
        let blanking = scene
            .add_view(ViewConfig {
                filter: Filter {
                    blank_never_captured: true,
                    cursors: false,
                },
                copies: Some(output),
                ..config(root)
            })
            .expect("a capture that blanks");
        let copying = scene
            .add_view(ViewConfig {
                copies: Some(output),
                ..config(root)
            })
            .expect("a capture that copies");
        let window = scene
            .add_view(ViewConfig {
                width: 570,
                height: 390,
                ..config(windows[5].0)
            })
            .expect("a window's view");
        Captured {
            scene,
            batch,
            effects,
            views: [output, blanking, copying, window]
                .into_iter()
                .map(|view| (view, std::collections::VecDeque::new()))
                .collect(),
            frames_in_flight,
            pointer,
            never_captured,
            committing: windows[5].1,
            fading,
            generation: 1,
            turn: 0,
            frame: 0,
        }
    }

    /// Applies turn `turn`'s batch, uncounted: the pointer moves, a window commits, the window
    /// never captured moves, another fades by a quarter, whole every fourth turn, and is rounded
    /// two turns in three; every 24 turns the scene locks, and 12 turns later unlocks.
    fn change(&mut self) {
        use yuna_types::{BufferRect, Point};

        self.turn += 1;
        self.generation += 1;
        let step = (self.turn % 2) as f64;
        self.batch.set_position(
            self.pointer,
            Point {
                x: step * 100.0 + 40.0,
                y: 40.0,
            },
        );
        self.batch.damage_surface(
            self.committing,
            self.generation,
            &[BufferRect {
                x: 10,
                y: 10,
                width: 20,
                height: 20,
            }],
        );
        self.batch.set_position(
            self.never_captured,
            Point {
                x: 1_210.3 + step * 30.0,
                y: 5.7,
            },
        );
        let opacity = 1.0 - (self.turn % 4) as f32 / 4.0;
        self.batch.set_opacity(self.fading, opacity);
        let radius = if self.turn.is_multiple_of(3) {
            0.0
        } else {
            12.0
        };
        self.batch.set_corner_radius(self.fading, radius);
        match self.turn % 24 {
            0 => self.batch.set_locked(true),
            12 => self.batch.set_locked(false),
            _ => {}
        }
        self.scene
            .apply(&self.batch, &mut self.effects)
            .expect("a turn");
        self.batch.clear();
    }

    /// Latches every view, then returns each view's oldest lists until it has its frames in
    /// flight less one out. Gives the allocations of the latches and of the returns, and adds
    /// what it latched to `latched`.
    fn latch_all(&mut self, latched: &mut Latched) -> (u64, u64) {
        use yuna_scene::Latch;

        self.frame += 1;
        let frame = yuna_types::FrameId(self.frame);
        let (mut latching, mut returning) = (0, 0);
        for (index, (view, out)) in self.views.iter_mut().enumerate() {
            let scene = &mut self.scene;
            let effects = &mut self.effects;
            let mut latch = None;
            latching += allocations_of(|| latch = Some(scene.latch(*view, frame, effects)));
            if let Some(Ok(Latch::List(list))) = latch {
                latched.lists[index] += 1;
                latched.copies += u32::from(list.copy_of().is_some());
                latched.locked += u32::from(list.locked());
                latched.groups += list.groups().len();
                latched.apart += list.groups().iter().filter(|group| group.apart).count();
                let runs = list.throughs().iter();
                latched.through += runs.map(|run| run.entries.len()).sum::<usize>();
                out.push_back(list);
            }
            while out.len() >= usize::from(self.frames_in_flight) {
                let Some(list) = out.pop_front() else {
                    break;
                };
                returning += allocations_of(|| scene.return_list(list, effects));
            }
        }
        (latching, returning)
    }
}

fn captures_a_windows_view_and_the_lock_allocate_nothing_once_warm() {
    for frames_in_flight in [1, 2] {
        let mut session = Captured::new(frames_in_flight);
        // Warm: six times the lock's cycle of 24 turns.
        let mut warming = Latched::default();
        for _ in 0..24 * 6 {
            session.change();
            session.latch_all(&mut warming);
        }
        let mut latched = Latched::default();
        let mut allocating = Vec::new();
        for _ in 0..24 * 2 {
            session.change();
            let (latching, returning) = session.latch_all(&mut latched);
            if latching != 0 || returning != 0 {
                allocating.push(format!(
                    "turn {}: {latching} in the latches, {returning} in the returns",
                    session.turn
                ));
            }
        }
        eprintln!(
            "{frames_in_flight} in flight, captures, a window's view and the lock: {latched:?}"
        );
        assert!(
            latched.lists.iter().all(|&lists| lists > 0)
                && latched.copies > 0
                && latched.locked > 0
                && latched.through > 0
                && latched.apart > 0,
            "{frames_in_flight} in flight: every view latched a list, a capture copied, the lock \
             showed, a snapshot, a preview and a window apart were drawn: {latched:?}"
        );
        assert!(
            allocating.is_empty(),
            "{frames_in_flight} in flight, warm latches of captures allocated: {allocating:?}"
        );
    }
}
