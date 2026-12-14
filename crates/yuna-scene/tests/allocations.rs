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
    println!("a warm latch and warm batches allocate nothing");
}

fn a_warm_latch_allocates_nothing_in_any_case_of_the_example() {
    // The counter counts: one box is one allocation.
    let boxed = allocations_of(|| drop(std::hint::black_box(Box::new(7u64))));
    assert_eq!(boxed, 1);
    let mut allocating = Vec::new();
    let mut unmeasured = Vec::new();
    for frames_in_flight in [1, 2] {
        for scene in latch::SCENES {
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
                    let shows = !matches!(case, "unchanged" | "overlap");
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
