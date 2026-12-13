//! Yuna's processes: what every program Yuna starts shares, a seat's programs contained under an
//! init of their own, what Yuna reads of a process, how it ends and reaps one, and random bytes
//! from the kernel
//! ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
//! [ADR-0175](../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)).
//!
//! This crate is level 2 of the crate map
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)):
//! it depends on no crate of Yuna's, and on two outside libraries, rustix for the system calls
//! and tracing for its warnings. `yuna` is its one caller. It builds a second executable,
//! `yuna-init` (`src/bin/yuna-init.rs`), whose logic is here, in `init.rs` and `guardian.rs`.
//!
//! # The parts
//!
//! - **Starting Yuna's own processes** (`child.rs`): [`spawn_own_process`] starts Xwayland or a
//!   seat's dbus-daemon, an [`OwnProcess`], as everything Yuna starts leaves it, the seats' inits
//!   included: one function between a fork and its exec, which gives a process its descriptors
//!   and no other, its session, its parent-death signal, and clears its ambient capabilities.
//!   [`raise_open_files_limit`] raises Yuna's own limit of open files, which each process gets
//!   back; [`find_program`] finds an executable on a search path (`process.rs`).
//! - **A seat's programs** (`seat.rs`): a [`Seat`] starts `yuna-init`, the seat's init, and asks
//!   it for programs ([`Seat::spawn`]) and signals ([`Seat::signal_program`],
//!   [`Seat::signal_seat`]); it reads the init's [`Report`]s, and tells which part of the seat a
//!   process is ([`Seat::member`]). The init runs each program under a guardian of its own
//!   (`init.rs`, `guardian.rs`); the two speak a private protocol (`protocol.rs`).
//! - **Reading a process** (`process.rs`, `tree.rs`): [`peer_pidfd`], [`has_exited`] and
//!   [`peer_credentials`], who is at the other end of a Unix socket; [`pid_of_pidfd`], the pid a
//!   pidfd names; [`lineage_under_yuna`], the processes above one; [`read_process`],
//!   [`living_under`] and [`living_under_confirmed`], what `/proc` says of a process and of those
//!   under one, a [`Process`] each.
//! - **Ending a process** (`process.rs`): [`kill`], [`reap`] and [`kill_and_reap`], through its
//!   pidfd, and how it ended, an [`End`].
//! - **The environment** (`environment.rs`): [`SHARED_VARIABLES`] and [`SHARED_PREFIXES`], the
//!   variables of Yuna's that everything it starts keeps, and [`is_kept`].
//! - **Random bytes** (`random.rs`): [`fill_random`].
//! - **Signals** (`signals.rs`): [`wake_on`], a pipe a handler writes to when a signal comes,
//!   which `yuna` watches for SIGTERM, SIGINT and SIGCHLD, and [`drain`].
//!
//! # A seat's two modes
//!
//! - **Namespace mode** ([`Containment::Namespace`]): the seat's programs run in new user, PID and
//!   mount namespaces, the user's uid and gid mapped to themselves, under the init as the
//!   namespace's pid 1, with a `/proc` of their own, so that a program's pid matches its `/proc`.
//!   When the init dies, by any cause, the kernel ends every process of the namespace. A
//!   program's `kill -1` reaches the processes of its own seat alone, its init apart, which the
//!   kernel shields from every signal it does not handle.
//! - **Tree mode** ([`Containment::Tree`]): the same tree without namespaces, the init and the
//!   guardians subreapers, so that a double fork stays in their tree. A seat asked in namespace
//!   mode runs in tree mode when the kernel refuses any step (Ubuntu's AppArmor, Docker's seccomp,
//!   Flatpak, a `/proc` it will not mount again); [`Seat::containment`] says which, and
//!   [`Seat::refusal`] why. A refusal by the kernel's policy is remembered for the process's
//!   life and logged once: a refusing kernel costs one try, not one per seat; a limit reached
//!   for a moment puts that seat alone in tree mode. Tests ask for tree mode.
//!
//! What tree mode leaves open: an init SIGKILLed, or ended by the OOM killer, at the same moment
//! as Yuna leaves its programs running, unless their guardians live to end them; a program that
//! sends the init SIGUSR1, its parent-death signal, ends the seat, as SIGKILL to it would;
//! programs see the machine's `/proc`, setuid programs elevate, a program's `kill(-1)` reaches
//! every process of the user's, the session's included, and the init cannot signal a process
//! of another user's.
//!
//! # What it promises
//!
//! - Everything Yuna starts, its own processes and its seats' inits, inherits none of Yuna's
//!   descriptors above 2 but those it is given, starts with the limit of open files Yuna started
//!   with, in a session of its own, and keeps none of Yuna's ambient capabilities.
//! - A process of [`spawn_own_process`] ends with Yuna, however Yuna ends: SIGKILL is its
//!   parent-death signal, set between its fork and its exec, and it reads its parent's pid again
//!   once the signal is set, so that a Yuna that ended before is caught too.
//! - A process is signalled and reaped through its pidfd alone, which names one process: never
//!   another that took its pid.
//! - A seat ends with Yuna, however Yuna ends, by SIGKILL and with its process group included,
//!   short of what tree mode leaves open (above): its first process's parent-death signal is set
//!   between its fork and its exec, and a pipe whose write end Yuna alone holds closes the race
//!   of a Yuna that ended before. Each process of the init is in a session of its own, outside
//!   Yuna's process group, and ignores every catchable signal it does not need, so that a
//!   program's `kill -1` ends none of them; a guardian acts on its parent-death signal only once
//!   its init's pidfd shows the init ended.
//! - A program runs with exactly the environment it is given, every signal at its default,
//!   standard input on `/dev/null`, in a process group of its own. [`Seat::spawn`] gives its pid
//!   as Yuna sees it, never the namespace's, or none for a program that ended at once and was
//!   reaped before Yuna could read it. Every process under its guardian is its, a double fork with
//!   `setsid` included: a signal to a program reaches its whole tree, SIGSTOP returning once every
//!   process is stopped; and the program counts among [`Seat::programs_alive`] until its tree has
//!   ended, its own process ended or not.
//! - A seat is signalled with an ending signal alone ([`SeatSignal`]): SIGTERM, followed by
//!   SIGCONT so that a stopped process acts on it, or SIGKILL. A program is frozen alone.
//! - [`fill_random`] fills its whole buffer, or returns an error.
//! - [`Seat::send_program_signal`] never waits for an answer, and none comes: a slowed program's
//!   stops and continues wake its caller once each, by its own timer.
//!
//! # The thread contract
//!
//! A parent-death signal follows the *thread* that forked, not the process: a [`Seat`] and a
//! process of [`spawn_own_process`] are started from a thread that lives as long as them, Yuna's
//! state thread; a seat is not `Send`. Either, started from a thread that then ends, is ended with
//! it.
//!
//! # Its bounds
//!
//! - [`has_exited`], [`reap`], [`Seat::ended`] and [`Seat::member`] never wait.
//!   [`Seat::read_reports`] never waits for a report; a malformed one ends the seat, within
//!   [`Seat::kill`]'s bounds. [`kill_and_reap`] waits at most a second for the process it killed
//!   to be torn down.
//! - [`Seat::start`] waits at most [`START_BOUND`], 5 s, for its init's hello and readiness, twice
//!   the first time the kernel refuses the namespaces; [`Seat::spawn`] and the signals wait at
//!   most [`ANSWER_BOUND`], 5 s, for their answer. The walks of one signal through a tree,
//!   SIGTERM's and its SIGCONT's together, take at most 2 s of it. [`Seat::kill`] waits at most
//!   [`ANSWER_BOUND`] in tree mode, or 2 s for Yuna's own walk when the init cannot be asked;
//!   in namespace mode a second for the namespace to empty; then a second to reap the init.
//! - A request to the init is at most 128 KiB, a report at most 4 KiB, with at most two
//!   descriptors; a seat runs at most 256 programs at once; it keeps at most
//!   [`MAX_UNREAD_REPORTS`], 1,024, reports its caller has not read.
//! - [`lineage_under_yuna`] reads at most 64 processes in `/proc`, [`Seat::member`] at most 256.
//!   [`living_under`] and [`Seat::processes`] read `/proc` once, without waiting: the tree
//!   alone, through each process's `children` files, or the whole of it on a kernel without
//!   them. A `children` file may skip a process as its siblings end: [`living_under_confirmed`]
//!   reads the whole of `/proc` when the files show none, and the walks of a signal end with a
//!   reading of the whole of it, a slowed program's steps apart.
//! - [`fill_random`] waits only while the kernel's random pool is not yet initialised, early in the
//!   machine's boot.
//! - `SO_PEERPIDFD`'s and `SO_PEERCRED`'s values and `struct sigaction`'s layout are x86_64's and
//!   aarch64's: the crate does not build for another architecture, and says so.
//!
//! # Its failure behaviour
//!
//! Each call returns its failure, as an [`io::Error`](std::io::Error) or as none, and never panics
//! on what the kernel, `/proc` or a seat's init answers. [`kill`] and [`kill_and_reap`] return
//! nothing: a process that could not be ended, or that outlives the bound, is left, and a warning
//! says so. A system call that fails in a program's child, before it runs its program, fails that
//! program's spawn with its error. [`raise_open_files_limit`] that fails leaves the limit as it
//! was.
//!
//! A seat's init that is missing, of another build, silent past its bound, or whose hello names
//! another process than the one Yuna started, is refused at the start, with its reason. A
//! malformed or oversized message from it, or an answer that does not come within its bound,
//! ends the seat, its whole tree in tree mode too, and the call returns the error; every program
//! it ran is then reported ended. The init itself never panics on what it reads: it exits with a
//! status that says why (`init.rs`), and its tree with it.
//!
//! A known limit: a guardian killed directly, by `kill -9` of its pid or by the OOM killer, loses
//! its program's own exit status, reported [`End::Unknown`]. Its program is reported ended, and
//! the processes it leaves stay in the seat under no program ([`Member::NoProgram`]), counted
//! nowhere, until they end or the seat does.
//!
//! # What it never does
//!
//! - It owns no event loop and starts no thread: it gives descriptors, pidfds and a seat's
//!   socket, which the caller watches in its own loop.
//! - It never sends `kill(-1)` outside a PID namespace: the init checks that it is the
//!   namespace's pid 1.
//! - It sets no `no_new_privs`: the user namespace refuses what it would.
//! - It holds globals of two kinds (`crates/map.toml`): state the operating system keeps for the
//!   whole process, the limit of open files it started with and the kernel's refusal of the
//!   namespaces; and each signal's pipe and mark, which its handler reads and writes, in Yuna's
//!   process and in `yuna-init`'s.
//! - Its `unsafe` code is in `process.rs`, `child.rs`, `signals.rs`, `init.rs` and `guardian.rs`,
//!   each block with why it is sound, listed with its count in `crates/map.toml`. In a child of
//!   Yuna's, between its fork and its exec, it makes only system calls, and allocates nothing.

mod child;
mod environment;
mod guardian;
mod init;
mod process;
mod protocol;
mod random;
mod seat;
mod signals;
mod tree;

pub use child::{OwnProcess, spawn_own_process};
pub use environment::{SHARED_PREFIXES, SHARED_VARIABLES, is_kept};
pub use init::run_yuna_init;
pub use process::{
    End, PeerCredentials, REAP_BOUND, find_program, has_exited, kill, kill_and_reap,
    lineage_under_yuna, peer_credentials, peer_pidfd, pid_of_pidfd, raise_open_files_limit, reap,
};
pub use random::fill_random;
pub use seat::{
    ANSWER_BOUND, Containment, INIT_EXECUTABLE, MAX_UNREAD_REPORTS, Member, ProgramStart, Report,
    START_BOUND, Seat, SeatSignal, Started, init_beside_current_exe,
};
pub use signals::{Interruption, drain, wake_on};
pub use tree::{Process, living_under, living_under_confirmed, read_process};
