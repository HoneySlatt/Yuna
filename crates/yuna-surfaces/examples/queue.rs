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

use std::process::ExitCode;
use std::time::Duration;

use yuna_surfaces::{Commit, Constraint, Effects, SUBSURFACE_DEPTH, SurfaceState, Surfaces, Token};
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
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
            eprintln!("usage: queue --list | queue <case> <repeats>");
            ExitCode::from(2)
        }
    }
}
