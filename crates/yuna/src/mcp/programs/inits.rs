//! Each agent seat's init, `yuna-init`, which runs the seat's programs
//! ([ADR-0174](../../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
//! [ADR-0175](../../../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)):
//! made at the seat's first `spawn`, never at `seat create`, watched in Yuna's loop, and ended
//! when its seat closes or Yuna stops.
//!
//! Its [`Seat`] starts the init in new user, PID and mount namespaces, or, where the kernel
//! refuses them, in tree mode, and runs each program under a guardian of its own: a program's
//! processes are exactly its guardian's tree, a double fork with `setsid` included, and the init
//! dies with Yuna however Yuna ends, its whole tree with it. A seat is started, and used, from
//! the state thread alone, as its parent-death signal follows the thread that started it.
//!
//! The init's report socket and its first process's pidfd are watched in the loop, each wake
//! named by its seat ([`Source::SeatInit`]): the sources only note the seat, and the reports
//! are read at the round's end, never waiting (`Programs::read_inits`). An init that ended
//! unexpectedly is forgotten, its programs told ended with what is known; the seat's next
//! `spawn` starts another.
//!
//! Its neighbours: `mod.rs` keeps the programs and reads the inits' reports into them; `pace.rs`
//! signals a program's tree; `../seats.rs` ends a closing seat's init.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::rc::Rc;

use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use yuna_process::{Containment, INIT_EXECUTABLE, Seat, init_beside_current_exe};
use yuna_types::SeatId;

use crate::rest::{Source, Wake, insert_source};
use crate::state::State;

/// The variable that, in a debug build, starts every seat's init in tree mode, as a kernel that
/// refuses the namespaces does: what the tests of that path use. It is read when the server
/// starts. A release build has neither the variable nor the switch.
#[cfg(debug_assertions)]
pub const SEATS_IN_TREE_MODE: &str = "YUNA_SEATS_IN_TREE_MODE";

/// The seats whose init's sources woke Yuna since the last look: what the round's end reads.
pub(super) type Woken = Rc<RefCell<Vec<SeatId>>>;

/// How the seats' programs are asked to be contained: in namespaces, unless a debug build's
/// [`SEATS_IN_TREE_MODE`] asks for tree mode.
pub(super) fn wanted_containment() -> Containment {
    #[cfg(debug_assertions)]
    if std::env::var_os(SEATS_IN_TREE_MODE).is_some_and(|value| value == "1") {
        return Containment::Tree;
    }
    Containment::Namespace
}

/// A seat's init, and the programs it runs.
#[derive(Debug)]
pub(super) struct SeatInit {
    pub(super) seat: Seat,
    /// The id `spawn` gave each program the init runs whose tree has not ended, by the init's own
    /// id for it.
    pub(super) programs: HashMap<u64, u64>,
    /// Its report socket's source and its first process's pidfd's, in the loop.
    sources: [RegistrationToken; 2],
}

impl SeatInit {
    /// Starts `seat`'s init, contained as `wanted`, or in tree mode where the kernel refuses the
    /// namespaces, and watches its reports and its end in `handle`'s loop, which note `seat` in
    /// `woken`. Waits at most [`yuna_process::START_BOUND`], twice the first time the kernel
    /// refuses. Refused, with why, when `yuna-init` is missing, of another build, or silent.
    pub(super) fn start(
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        wanted: Containment,
        woken: &Woken,
    ) -> Result<SeatInit, String> {
        let init = init_path().map_err(|error| {
            format!(
                "its seat's init cannot start: {error}. `cargo build -p yuna-process` builds \
                 {INIT_EXECUTABLE} beside Yuna's own executable, as a build of the workspace does"
            )
        })?;
        let started = Seat::start_with_init(&init, wanted)
            .map_err(|error| format!("its seat's init cannot start: {error}"))?;
        let watch = |fd: io::Result<std::os::fd::OwnedFd>| {
            let fd = fd.map_err(|error| error.to_string())?;
            let woken = woken.clone();
            insert_source(
                handle,
                Wake::of_seat(Source::SeatInit, seat),
                Generic::new(fd, Interest::READ, Mode::Level),
                move |_, _, _| {
                    woken.borrow_mut().push(seat);
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|error| error.error.to_string())
        };
        let reports = watch(started.reports().try_clone_to_owned())
            .map_err(|error| format!("its seat's init cannot be watched: {error}"))?;
        let ended = match watch(started.init_pidfd().as_fd().try_clone_to_owned()) {
            Ok(ended) => ended,
            Err(error) => {
                handle.remove(reports);
                return Err(format!("its seat's init cannot be watched: {error}"));
            }
        };
        match started.refusal() {
            Some(refusal) => tracing::info!(
                seat = seat.0,
                containment = ?started.containment(),
                %refusal,
                "a seat's init started, its namespaces refused"
            ),
            None => tracing::info!(
                seat = seat.0,
                containment = ?started.containment(),
                "a seat's init started"
            ),
        }
        Ok(SeatInit {
            seat: started,
            programs: HashMap::new(),
            sources: [reports, ended],
        })
    }

    /// Takes its sources out of `handle`'s loop, and ends it: every process of its seat ends, as
    /// [`Seat::kill`] says, within its bounds.
    pub(super) fn end(mut self, handle: &LoopHandle<'static, State>) {
        for source in self.sources {
            handle.remove(source);
        }
        self.seat.kill();
    }

    /// Takes its sources out of `handle`'s loop, the init having ended by itself.
    pub(super) fn forget(self, handle: &LoopHandle<'static, State>) {
        for source in self.sources {
            handle.remove(source);
        }
    }
}

/// Where `yuna-init` is: beside Yuna's executable, or, for a test's binary that cargo built in
/// `target/<profile>/deps/`, in `target/<profile>/`, where cargo builds it. The error names the
/// path beside the executable.
fn init_path() -> io::Result<PathBuf> {
    let beside = init_beside_current_exe();
    if beside.is_ok() {
        return beside;
    }
    let executable = std::env::current_exe()?;
    let built = executable
        .parent()
        .filter(|folder| folder.file_name().is_some_and(|name| name == "deps"))
        .and_then(|deps| deps.parent())
        .map(|profile| profile.join(INIT_EXECUTABLE))
        .filter(|path| path.is_file());
    built.map_or(beside, Ok)
}
