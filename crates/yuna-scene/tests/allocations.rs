//! A warm latch allocates nothing
//! ([ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)):
//! every case of the `latch` example, on every scene, run enough times to warm up, then twice with
//! the allocations of its latch, and of its list's return, counted. Each runs with one frame in
//! flight, and with two: then a list stays out while the next latch fills the view's other list,
//! and the lists take turns, so that both are warm and each is counted. A list's storage is warm
//! once it was latched past the buffer ages, whose damage it holds.
//!
//! The count comes from a global allocator that counts while the test turns it on: a test binary
//! of its own holding one test, so that no other test runs beside it, and an allocator of this
//! binary alone, never of the crate's. The batch each case applies is not counted: applying may
//! allocate (a new node, a new group's children); `--nocapture` prints what it took.

#![expect(
    unsafe_code,
    reason = "a counting global allocator implements `GlobalAlloc`, an unsafe trait, by calling the system's"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[path = "../examples/latch.rs"]
mod latch;

/// The system's allocator, counting the allocations made while counting is on. The binary holds
/// one test, so that no other test's allocations are counted.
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

#[test]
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
