//! Yuna's processes: what every program Yuna starts shares, what Yuna reads of a process, how it
//! ends and reaps one, and random bytes from the kernel
//! ([ADR-0175](../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)).
//!
//! This crate is level 2 of the crate map
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)):
//! it depends on no crate of Yuna's, and on two outside libraries, rustix for the system calls
//! and tracing for its warnings. `yuna` is its one caller.
//!
//! # The parts
//!
//! - **Starting a program** (`process.rs`): [`keep_descriptors_from_the_program`] and
//!   [`give_descriptors`] set up a [`Command`](std::process::Command) before its spawn;
//!   [`raise_open_files_limit`] raises Yuna's own limit, which each program gets back;
//!   [`find_program`] finds an executable on a search path.
//! - **Reading a process** (`process.rs`): [`peer_pidfd`] and [`has_exited`], who is at the other
//!   end of a Unix socket; [`read_stat`] and [`lineage_under_yuna`], what `/proc` says of a
//!   process and of those above it.
//! - **Ending a process** (`process.rs`): [`kill`], [`reap`] and [`kill_and_reap`], through its
//!   pidfd, and how it ended, an [`End`].
//! - **The environment** (`environment.rs`): [`SHARED_VARIABLES`] and [`SHARED_PREFIXES`], the
//!   variables of Yuna's that everything it starts keeps, and [`is_kept`].
//! - **Random bytes** (`random.rs`): [`fill_random`].
//!
//! # What it promises
//!
//! - A program set up by [`keep_descriptors_from_the_program`] inherits none of Yuna's
//!   descriptors above 2 but those [`give_descriptors`] names, and starts with the limit of open
//!   files Yuna started with.
//! - A process is signalled and reaped through its pidfd alone, which names one process: never
//!   another that took its pid.
//! - [`fill_random`] fills its whole buffer, or returns an error.
//!
//! # Its bounds
//!
//! - [`has_exited`] and [`reap`] never wait. [`kill_and_reap`] waits at most a second for the
//!   process it killed to be torn down.
//! - [`lineage_under_yuna`] reads at most 64 processes in `/proc`.
//! - [`fill_random`] waits only while the kernel's random pool is not yet initialised, early in the
//!   machine's boot.
//! - `SO_PEERPIDFD`'s value is x86_64's and aarch64's: the crate does not build for another
//!   architecture, and says so.
//!
//! # Its failure behaviour
//!
//! Each call returns its failure, as an [`io::Error`](std::io::Error) or as none, and never panics
//! on what the kernel or `/proc` answers. [`kill`] and [`kill_and_reap`] return nothing: a process
//! that could not be ended, or that outlives the bound, is left, and a warning says so. A system
//! call that fails in a program's child, before it runs its program, fails that program's spawn
//! with its error. [`raise_open_files_limit`] that fails leaves the limit as it was.
//!
//! # What it never does
//!
//! - It owns no event loop and starts no thread: it gives pidfds, which the caller watches in its
//!   own loop.
//! - It holds one global, the limit of open files the process started with: state the operating
//!   system keeps for the whole process (`crates/map.toml`).
//! - Its `unsafe` code is in `process.rs` alone, each block with why it is sound, listed with its
//!   count in `crates/map.toml`. In a program's child, between its fork and its exec, it makes
//!   only system calls, and allocates nothing.

mod environment;
mod process;
mod random;

pub use environment::{SHARED_PREFIXES, SHARED_VARIABLES, is_kept};
pub use process::{
    End, ProcessStat, REAP_BOUND, find_program, give_descriptors, has_exited,
    keep_descriptors_from_the_program, kill, kill_and_reap, lineage_under_yuna, peer_pidfd,
    raise_open_files_limit, read_stat, reap,
};
pub use random::fill_random;
