//! The queue's steady-state loops, for callgrind and DHAT: each case sets its surfaces up, then
//! repeats one frame's inputs a fixed count, timed by nothing, so that the instructions and the
//! allocations it counts are those of `n` frames, which the machine's load does not move.
//!
//! ```sh
//! queue --list               # the cases, one a line
//! queue <case> <repeats>     # sets the case up, runs 1,000 frames to warm up, then <repeats>
//! ```
//!
//! A case's setup and warm-up are the same whatever the repeats, so the difference between runs of
//! `n` and `2n` repeats is `n` frames: equal totals of allocations mean none a frame, and half the
//! difference of instructions is a frame's. The cases:
//!
//! - `plain`: a window commits a buffer with no constraint; it applies within the commit.
//! - `game`: a window commits a buffer with a fence, which clears afterwards.
//! - `video`: a synchronised subsurface commits a fenced buffer, then its window commits; the
//!   fence clears and both apply in one batch.
//! - `column`: a transaction over three windows, each committing its tagged update.
//! - `chain`: a chain of synchronised subsurfaces 64 deep (`SUBSURFACE_DEPTH`) under one window:
//!   every surface commits from the bottom up, then the window, which applies all 65.
//! - `flood`: a window whose first update never clears commits on: every commit merges at the
//!   bound.
//!
//! `--time-bounds <repeats>` times instead the two worst cases at the bounds, which run on the
//! state thread and may take more than a frame. Each repeat sets its case up afresh, untimed, then
//! times the one call:
//!
//! - `client-gone`: a client with [`SURFACES_PER_CLIENT`] surfaces, each holding
//!   [`QUEUE_PER_SURFACE`] updates that a fence never cleared holds, goes
//!   (`Surfaces::client_gone`);
//! - `window-destroyed`: a window with [`SUBSURFACES_PER_WINDOW`] less one synchronised
//!   subsurfaces, each queue full, every update of theirs reached by the window's held updates, is
//!   destroyed (`Surfaces::destroy`), its children's updates then applying on their own.
//!
//! It prints the median, the 99th percentile and the longest of each, in milliseconds, then what
//! the machine's other programs used meanwhile, read each second by `yuna_bench::machine`. Build
//! it for release, and run it alone among measurements, on an idle machine:
//!
//! ```sh
//! nix develop -c cargo build --release -p yuna-surfaces --example queue
//! nix develop -c target/release/examples/queue --time-bounds 20
//! ```

use std::process::ExitCode;
use std::time::{Duration, Instant};

use yuna_bench::{machine::MachineWatch, sandbox::RENDER_NODE};
use yuna_surfaces::{
    Commit, Constraint, Effects, QUEUE_PER_SURFACE, SUBSURFACE_DEPTH, SUBSURFACES_PER_WINDOW,
    SURFACES_PER_CLIENT, SurfaceState, Surfaces, Token,
};
use yuna_types::{ClientId, SurfaceId};

const CASES: [&str; 6] = ["plain", "game", "video", "column", "chain", "flood"];
const WARM_UP: u64 = 1_000;
const CLIENT: ClientId = ClientId(1);
const WINDOW: SurfaceId = SurfaceId(1);

/// A record as small as the core's will be large: a buffer, and what it displaced.
#[derive(Debug, Default)]
struct Record {
    buffer: Option<u64>,
}

/// What a record gives back: a displaced buffer, or a whole record dropped.
struct Released(
    #[expect(dead_code, reason = "held only to be dropped, as the core's would be")] Option<u64>,
);

impl From<Record> for Released {
    fn from(record: Record) -> Self {
        Released(record.buffer)
    }
}

impl SurfaceState for Record {
    type Displaced = Released;

    fn commit(pending: &mut Self) -> Self {
        std::mem::take(pending)
    }

    fn lay_over(&mut self, newer: Self) -> Released {
        Released(match newer.buffer {
            Some(buffer) => self.buffer.replace(buffer),
            None => None,
        })
    }

    fn has_new_content(&self) -> bool {
        self.buffer.is_some()
    }
}

/// The surfaces, the effects' buffer, and the next token to give.
struct Bench {
    surfaces: Surfaces<Record>,
    effects: Effects<Released>,
    next_token: u64,
}

impl Bench {
    fn new() -> Self {
        Bench {
            surfaces: Surfaces::new(),
            effects: Effects::new(),
            next_token: 1,
        }
    }

    fn create(&mut self, surface: SurfaceId) {
        self.surfaces.create(surface, CLIENT, &mut self.effects);
    }

    fn token(&mut self) -> Token {
        let token = Token(self.next_token);
        self.next_token += 1;
        token
    }

    /// Attaches `buffer` and commits with `constraints` and `transaction`.
    fn commit(&mut self, surface: SurfaceId, buffer: u64, commit: Commit<'_>) {
        if let Some(pending) = self.surfaces.pending_mut(surface) {
            pending.buffer = Some(buffer);
        }
        self.surfaces
            .commit(surface, commit, Duration::ZERO, &mut self.effects);
        self.effects.drain_displaced().for_each(drop);
    }

    fn clear(&mut self, token: Token) {
        self.surfaces
            .cleared(token, Duration::ZERO, &mut self.effects);
        self.effects.drain_displaced().for_each(drop);
    }
}

/// Sets `case` up: its surfaces and, for `flood`, the update that never clears.
fn set_up(case: &str) -> Bench {
    let mut bench = Bench::new();
    bench.create(WINDOW);
    match case {
        "video" => {
            bench.create(SurfaceId(2));
            let _ = bench
                .surfaces
                .set_parent(SurfaceId(2), Some(WINDOW), &mut bench.effects);
        }
        "column" => {
            bench.create(SurfaceId(2));
            bench.create(SurfaceId(3));
        }
        "chain" => {
            for depth in 1..=SUBSURFACE_DEPTH as u64 {
                let child = SurfaceId(depth + 1);
                bench.create(child);
                let _ =
                    bench
                        .surfaces
                        .set_parent(child, Some(SurfaceId(depth)), &mut bench.effects);
            }
        }
        "flood" => {
            let never = Constraint::Content(Token(u64::MAX));
            bench.commit(
                WINDOW,
                0,
                Commit {
                    constraints: &[never],
                    transaction: None,
                },
            );
        }
        _ => {}
    }
    bench
}

/// One frame of `case`.
fn frame(bench: &mut Bench, case: &str, frame: u64) {
    match case {
        "plain" => bench.commit(WINDOW, frame, Commit::default()),
        "game" | "flood" => {
            let fence = bench.token();
            let constraints = [Constraint::Content(fence)];
            bench.commit(
                WINDOW,
                frame,
                Commit {
                    constraints: &constraints,
                    transaction: None,
                },
            );
            if case == "game" {
                bench.clear(fence);
            }
        }
        "video" => {
            let fence = bench.token();
            let constraints = [Constraint::Content(fence)];
            bench.commit(
                SurfaceId(2),
                frame,
                Commit {
                    constraints: &constraints,
                    transaction: None,
                },
            );
            bench.commit(WINDOW, frame, Commit::default());
            bench.clear(fence);
        }
        "column" => {
            let members = [WINDOW, SurfaceId(2), SurfaceId(3)];
            let transaction =
                bench
                    .surfaces
                    .open_transaction(&members, Duration::ZERO, &mut bench.effects);
            for member in members {
                bench.commit(
                    member,
                    frame,
                    Commit {
                        constraints: &[],
                        transaction,
                    },
                );
            }
        }
        "chain" => {
            for surface in (1..=SUBSURFACE_DEPTH as u64 + 1).rev() {
                bench.commit(SurfaceId(surface), frame, Commit::default());
            }
        }
        _ => unreachable!("main checks the case"),
    }
}

/// Commits `buffer` on `surface`, held by a fence that never clears.
fn commit_held(bench: &mut Bench, surface: SurfaceId, buffer: u64) {
    let fence = bench.token();
    bench.commit(
        surface,
        buffer,
        Commit {
            constraints: &[Constraint::Content(fence)],
            transaction: None,
        },
    );
}

/// `client-gone`: the client's surfaces, each queue full of held updates.
fn set_up_client_gone() -> Bench {
    let mut bench = Bench::new();
    for surface in 1..=SURFACES_PER_CLIENT as u64 {
        bench.create(SurfaceId(surface));
        for update in 0..QUEUE_PER_SURFACE as u64 {
            commit_held(&mut bench, SurfaceId(surface), update);
        }
    }
    bench
}

/// `window-destroyed`: the window's children, synchronised, each queue full, every update of
/// theirs taken by one of the window's held updates.
fn set_up_window_destroyed() -> Bench {
    let mut bench = Bench::new();
    bench.create(WINDOW);
    let children = (2..=SUBSURFACES_PER_WINDOW as u64).map(SurfaceId);
    for child in children.clone() {
        bench.create(child);
        let _ = bench
            .surfaces
            .set_parent(child, Some(WINDOW), &mut bench.effects);
    }
    for update in 0..QUEUE_PER_SURFACE as u64 {
        for child in children.clone() {
            bench.commit(child, update, Commit::default());
        }
        commit_held(&mut bench, WINDOW, update);
    }
    bench
}

/// The median, the 99th percentile and the longest of `times`, in milliseconds; sorts `times`.
fn spread(times: &mut [Duration]) -> String {
    times.sort_unstable();
    let at = |fraction: f64| {
        let index = ((times.len() - 1) as f64 * fraction).round() as usize;
        times[index].as_secs_f64() * 1_000.0
    };
    format!("{:.2} | {:.2} | {:.2}", at(0.5), at(0.99), at(1.0))
}

/// Times the two worst cases at the bounds `repeats` times each, alternating (`--time-bounds`).
fn time_bounds(repeats: usize) {
    let mut client_gone = Vec::with_capacity(repeats);
    let mut window_destroyed = Vec::with_capacity(repeats);
    let watch = MachineWatch::start(RENDER_NODE);
    for _ in 0..repeats {
        let mut bench = set_up_client_gone();
        let start = Instant::now();
        bench.surfaces.client_gone(CLIENT, &mut bench.effects);
        bench.effects.drain_displaced().for_each(drop);
        client_gone.push(start.elapsed());
        assert!(
            bench.surfaces.current(WINDOW).is_none(),
            "the client's surfaces are gone"
        );

        let mut bench = set_up_window_destroyed();
        let last = SurfaceId(SUBSURFACES_PER_WINDOW as u64);
        let held = bench
            .surfaces
            .current(last)
            .and_then(|record| record.buffer);
        assert_eq!(held, None, "the window's held updates hold its children's");
        let start = Instant::now();
        assert!(bench.surfaces.destroy(WINDOW, &mut bench.effects));
        bench.effects.drain_displaced().for_each(drop);
        window_destroyed.push(start.elapsed());
        // The children's updates applied on their own: the last one shows its last buffer.
        let shown = bench
            .surfaces
            .current(last)
            .and_then(|record| record.buffer);
        assert_eq!(
            shown,
            Some(QUEUE_PER_SURFACE as u64 - 1),
            "{last:?} shows {shown:?}"
        );
    }
    let load = watch.finish();
    println!("{repeats} repeats of each case, alternating");
    println!();
    println!("| Case | Median | 99th | Longest |");
    println!("|---|---:|---:|---:|");
    println!("| client-gone | {} |", spread(&mut client_gone));
    println!("| window-destroyed | {} |", spread(&mut window_destroyed));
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, repeats] if flag == "--time-bounds" => match repeats.parse::<usize>() {
            Ok(repeats) if repeats > 0 => {
                time_bounds(repeats);
                ExitCode::SUCCESS
            }
            _ => {
                eprintln!("repeats: a whole number above 0");
                ExitCode::from(2)
            }
        },
        [list] if list == "--list" => {
            for case in CASES {
                println!("{case}");
            }
            ExitCode::SUCCESS
        }
        [case, repeats] if CASES.contains(&case.as_str()) => {
            let Ok(repeats) = repeats.parse::<u64>() else {
                eprintln!("repeats: a whole number");
                return ExitCode::from(2);
            };
            let mut bench = set_up(case);
            for n in 0..WARM_UP + repeats {
                frame(&mut bench, case, n + 1);
            }
            // What the case's last surface shows: the deepest of the chain, the window otherwise.
            let last = match case.as_str() {
                "chain" => SurfaceId(SUBSURFACE_DEPTH as u64 + 1),
                "video" => SurfaceId(2),
                _ => WINDOW,
            };
            let shown = bench.surfaces.current(last).and_then(|r| r.buffer);
            println!("{case}: {last:?} shows {shown:?}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!(
                "usage: queue --list | queue <case> <repeats> | queue --time-bounds <repeats>"
            );
            ExitCode::from(2)
        }
    }
}
