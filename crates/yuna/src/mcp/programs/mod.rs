//! The programs an agent starts through `spawn`, in `yuna mcp`
//! ([ADR-0033](../../../../../docs/adr/0033-the-mcp-server.md),
//! [ADR-0078](../../../../../docs/adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md)).
//!
//! Each program gets an environment of its own (`environment.rs`) and its seat's throwaway home
//! (`homes.rs`). Its standard input is `/dev/null`; its output and errors go, through a pipe
//! Yuna reads, to a log the agent reads through `spawn log` (`log.rs`). A seat's two buses, its
//! accessibility bus and its session bus (`../accessibility/bus.rs`), each run `dbus-daemon` with
//! an environment of Yuna's kept variables alone: their own folders, `seat-<id>.a11y` and
//! `seat-<id>.session`, are in the programs' folder (`folder.rs`).
//! When a seat closes, its home goes with its programs' logs and runtime folders.
//!
//! Each program runs under its seat's init, a guardian of its own above it, in the seat's
//! namespace where the kernel allows it (`inits.rs`,
//! [ADR-0174](../../../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)):
//! its processes are exactly its guardian's tree, a double fork with `setsid` included, which
//! `stop` signals and `freeze`, `thaw` and `slow` stop and continue (`pace.rs`). The init tells
//! Yuna when a program ends, and when its whole tree has: a program counts among the
//! [`MAX_RUNNING`] until then. A client's program is the one whose tree its process was in when
//! it connected ([`Programs::program_of`]). The init dies with Yuna however Yuna ends, and its
//! whole seat with it. When a seat closes, its init ends every process of the seat (`../seats.rs`).
//!
//! This module holds [`Programs`] and each [`Program`]. Their other parts are modules of their
//! own, each read alone:
//!
//! - `inits.rs`: each seat's init, made at its first program, watched in the loop;
//! - `pace.rs`: a program frozen, thawed or slowed, and its pace ended;
//! - `environment.rs`: the variables a program and a seat's `dbus-daemon` get;
//! - `homes.rs`: the seats' throwaway homes, and their folder in `TMPDIR`;
//! - `log.rs`: a program's log, and the source that reads its output into it;
//! - `folder.rs`: the programs' folder and the homes', their locks, and the sweep of the folders
//!   no living Yuna holds;
//! - `processes.rs`: the processes under Yuna outside its seats, found through `/proc`,
//!   signalled, reaped and ended, and every process under it on the fatal path;
//! - `tests.rs`: their tests.

mod environment;
mod folder;
mod homes;
mod inits;
mod log;
mod pace;
mod processes;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use calloop::{LoopHandle, RegistrationToken};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{Pid, Signal, WaitStatus};

use yuna_ipc::ProtocolError;
use yuna_process::{
    Containment, Member, Process, ProgramStart, Report, SeatSignal, Started, has_exited,
};
use yuna_types::SeatId;

use crate::compositor::{ClientProcess, Identity};
use crate::rest::{Source, Wake};
use crate::state::State;
use crate::xwayland::X11Display;
use environment::{add_accessibility_variables, program_environment};
use folder::{FolderLocks, PROGRAMS_FOLDER, remove_folder};
use homes::{Homes, add_home_variables, needs_home};
use inits::{SeatInit, Woken};
use log::{LogSize, ProgramLog, Throttled, watch_output};
use pace::{PaceSteps, unpace};
use processes::reap_children;

pub use environment::{
    ACCESSIBILITY_VARIABLES, BUS_VARIABLE, NO_ACCESSIBILITY_VARIABLES, SEAT_VARIABLE, SeatBuses,
    daemon_environment,
};
pub use folder::LOCK_FILE;
pub use homes::HOMES_LINK;
#[cfg(debug_assertions)]
pub use inits::SEATS_IN_TREE_MODE;
pub use log::{LOG_HEAD, LOG_TAIL, LOGS_SHARE, LogRead, THROTTLE};
pub use pace::{PACE_PERIOD, Pace};
pub use processes::{END_GRACE, KILL_WAIT, any_alive, end_after_panic, signal_all};
/// How a program ended: [`End::Unknown`] when its guardian, or its seat's init, was killed
/// before it could say.
pub use yuna_process::End;

/// How many programs may run at once.
pub const MAX_RUNNING: usize = 64;

/// How many programs are remembered, those that ended included; past it, the oldest that ended
/// is forgotten, and its log deleted.
pub const MAX_KEPT: usize = 128;

/// How many characters of an argument, a variable's name or its value Yuna's own refusals of a
/// start show: its first 64, so that a refusal stays a sentence whatever the request, and fits
/// what a `spawn` that waits for its seat's bus reserved for its answer
/// (`tools::spawn_reservation`). A program's guardian that cannot start it names the program
/// whole, its sentence cut to 1,024 bytes (`yuna-process`'s `REASON_MAX`), which fits that
/// reservation too.
const SHOWN_CHARACTERS: usize = 64;

/// `text` as a refusal shows it: its first [`SHOWN_CHARACTERS`], escaped, `…` after them when
/// it has more.
fn shown(text: &str) -> String {
    match text.char_indices().nth(SHOWN_CHARACTERS) {
        Some((end, _)) => format!("{:?}…", &text[..end]),
        None => format!("{text:?}"),
    }
}

/// A program started by `spawn`.
#[derive(Debug)]
pub struct Program {
    /// Its id, from 1, never reused.
    pub id: u64,
    /// The seat it was started on.
    pub seat: SeatId,
    /// Its process's pid as Yuna and the agent's own shell see it, never its seat's namespace's;
    /// none for a program that had ended, and been reaped, before Yuna read it.
    pub pid: Option<Pid>,
    pub command: Vec<String>,
    /// Whether it was started with accessibility, on its seat's bus.
    pub accessible: bool,
    /// How its seat's init contains it: in namespaces, or as a tree where the kernel refused
    /// them.
    pub containment: Containment,
    /// How its own process ended; none while it runs.
    pub end: Option<End>,
    /// Its log file: its standard output and errors, in the order they came, its first bytes,
    /// then a ring of its newest once it wrote more ([`ProgramLog`]).
    pub log: PathBuf,
    /// The last protocol error one of its Wayland clients was ended for.
    pub protocol_error: Option<ProtocolError>,
    /// When it started, and when its own process was reaped: a client connected between was
    /// its, when its process was the program's or under it ([`Programs::program_of`]).
    started: Instant,
    reaped: Option<Instant>,
    /// Its id in its seat's init, which a signal to its tree names.
    in_init: u64,
    /// Whether a process of its tree runs: its own, or one it left under its guardian.
    tree_runs: bool,
    log_state: Rc<RefCell<ProgramLog>>,
    pace: Rc<Cell<Pace>>,
    /// The timer that stops and continues it while it is slowed.
    pace_timer: Option<RegistrationToken>,
    /// Times its pace's timer woke Yuna.
    pace_wakes: Rc<Cell<u64>>,
}

/// What woke Yuna for one program: what the `rest` tool names it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramWakes {
    pub seat: SeatId,
    pub program: u64,
    /// Rounds in which it wrote to its output, or closed it.
    pub output: u64,
    /// Times its pace stopped or continued it.
    pub pace: u64,
}

impl Program {
    /// A program just started, of `command`, its log at `log`, each number its description
    /// gives at its widest but those of its log, which a log of the test's counts: for the tests
    /// of what a `spawn` that waits reserves (`tools/reservations.rs`).
    #[cfg(test)]
    pub(crate) fn widest_for_test(command: Vec<String>, log: PathBuf) -> Program {
        let log_file = fs::File::open("/dev/null").expect("/dev/null opens");
        Program {
            id: u64::MAX,
            seat: SeatId(u64::MAX),
            pid: Pid::from_raw(i32::MAX),
            command,
            accessible: false,
            containment: Containment::Namespace,
            end: None,
            log,
            protocol_error: None,
            started: Instant::now(),
            reaped: None,
            in_init: 0,
            tree_runs: false,
            log_state: Rc::new(RefCell::new(ProgramLog::new(log_file, LogSize::Whole))),
            pace: Rc::new(Cell::new(Pace::Free)),
            pace_timer: None,
            pace_wakes: Rc::default(),
        }
    }

    /// What woke Yuna for it.
    pub fn wakes(&self) -> ProgramWakes {
        ProgramWakes {
            seat: self.seat,
            program: self.id,
            output: self.log_state.borrow().wakes,
            pace: self.pace_wakes.get(),
        }
    }

    /// Bytes of output its log holds.
    pub fn log_kept(&self) -> u64 {
        self.log_state.borrow().kept()
    }

    /// Whether a process of its tree still runs, as its seat's init last told: the program, or
    /// one it left under its guardian, whatever its group or session.
    pub fn tree_runs(&self) -> bool {
        self.tree_runs
    }

    /// Bytes of output its log dropped: past its first [`LOG_HEAD`] and before its newest
    /// [`LOG_TAIL`].
    pub fn log_dropped(&self) -> u64 {
        self.log_state.borrow().dropped()
    }

    /// How it is paced now: free once its whole tree has ended, whatever it was asked.
    pub fn pace(&self) -> Pace {
        match self.pace.get() {
            Pace::Free => Pace::Free,
            paced if self.tree_runs => paced,
            _ => Pace::Free,
        }
    }

    /// Up to `max_bytes` of its log from byte `from` of its output, or its newest without, its
    /// text cut where it would cost more than `text_budget` in a reply's line: at its end from
    /// `from`, at its start for the newest (`ProgramLog::read`).
    pub fn read_log(
        &self,
        from: Option<u64>,
        max_bytes: u64,
        text_budget: usize,
    ) -> Result<LogRead, String> {
        self.log_state.borrow().read(from, max_bytes, text_budget)
    }
}

/// What `spawn` asks to start.
#[derive(Debug)]
pub struct Start {
    /// The program and its arguments; the program is looked for in the program's `PATH`.
    pub command: Vec<String>,
    /// Variables added to its environment, or replacing what it would have.
    pub env: BTreeMap<String, String>,
    /// Its working folder; Yuna's own without one.
    pub cwd: Option<PathBuf>,
    /// The addresses of its seat's two buses, when it is started with accessibility.
    pub accessibility: Option<SeatBuses>,
}

/// The programs of one `yuna mcp`, their seats' inits, the folder of the seats' sockets, the
/// programs' logs and their runtime folders, and the seats' homes.
#[derive(Debug)]
pub struct Programs {
    folder: PathBuf,
    /// The folder itself and its [`LOCK_FILE`], locked while this Yuna lives (`folder.rs`).
    _locks: FolderLocks,
    homes: Homes,
    list: Vec<Program>,
    next_id: u64,
    /// The output sources that stopped reading once their program wrote more than its log
    /// keeps, until the next [`THROTTLE`] ends.
    throttled: Throttled,
    /// Each agent seat's init, made at its first program, until the seat closes, Yuna stops, or
    /// the init ends by itself.
    inits: BTreeMap<SeatId, SeatInit>,
    /// How a seat's init is asked to contain its programs.
    wanted: Containment,
    /// The seats whose init woke Yuna since the last look.
    woken: Woken,
    /// The slowed programs' stops and continues their timers made due, sent at the round's end.
    pace_steps: PaceSteps,
    /// The programs whose own process ended since the events were last recorded, with their seats.
    exits: Vec<(SeatId, u64, End)>,
}

/// Removes the folders that no living Yuna holds, those a Yuna killed by SIGKILL left: in
/// `runtime_dir`, the seats' sockets and the programs' logs; in the temporary folder, the seats'
/// homes. Any process of the user's may call it at any time (`folder.rs`).
pub fn sweep_folders(runtime_dir: &Path) {
    PROGRAMS_FOLDER.remove_stale(runtime_dir);
    folder::HOMES_FOLDER.remove_stale(&homes::temp_dir());
}

impl Programs {
    /// Creates the folder of the seats' sockets, the programs' logs and their runtime folders,
    /// `yuna-mcp-<pid>` in `runtime_dir`, readable by its user alone, and locks it and its
    /// [`LOCK_FILE`] for as long as this Yuna lives (`folder.rs`). The seats' homes go in the
    /// temporary folder (`homes.rs`), each made at its seat's first program.
    pub fn new(runtime_dir: &Path) -> io::Result<Programs> {
        let homes = Homes::new(homes::temp_dir());
        let (folder, locks) = PROGRAMS_FOLDER.make(runtime_dir)?;
        Ok(Programs {
            folder,
            _locks: locks,
            homes,
            list: Vec::new(),
            next_id: 1,
            throttled: Throttled::default(),
            inits: BTreeMap::new(),
            wanted: inits::wanted_containment(),
            woken: Rc::default(),
            pace_steps: Rc::default(),
            exits: Vec::new(),
        })
    }

    /// Has its programs' ids start at `first`, before any is started: a front's seats count
    /// apart ([`super::Server::serve_front`]).
    pub fn start_ids_at(&mut self, first: u64) {
        self.next_id = first;
    }

    /// Where seat `seat`'s Wayland socket goes, in the folder.
    pub fn socket_path(&self, seat: SeatId) -> PathBuf {
        self.folder.join(format!("seat-{}", seat.0))
    }

    /// The folder of seat `seat`'s accessibility bus, in the folder.
    pub fn accessibility_folder(&self, seat: SeatId) -> PathBuf {
        self.folder.join(format!("seat-{}.a11y", seat.0))
    }

    /// The folder of seat `seat`'s session bus, in the folder, beside its accessibility bus's.
    pub fn session_folder(&self, seat: SeatId) -> PathBuf {
        self.folder.join(format!("seat-{}.session", seat.0))
    }

    /// A log at `path`, made anew, kept as a program's is: the write end of a pipe whose output
    /// a source of `handle`'s loop reads into it, its first [`LOG_HEAD`] bytes and its newest
    /// [`LOG_TAIL`], throttled past them with the programs' own. What one of `seat`'s
    /// dbus-daemons writes goes there.
    pub fn bounded_log(
        &self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        path: &Path,
    ) -> io::Result<OwnedFd> {
        let log = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        let (output_read, output_write) = pipe_with(PipeFlags::CLOEXEC)?;
        let log_state = Rc::new(RefCell::new(ProgramLog::new(log, LogSize::Whole)));
        let wake = Wake::of_seat(Source::AccessibilityLog, seat);
        watch_output(handle, wake, output_read, log_state, self.throttled.clone())?;
        Ok(output_write)
    }

    /// The folder of the seats' sockets, the programs' logs and their runtime folders.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The programs of `seat` remembered, in the order they started.
    pub fn list(&self, seat: SeatId) -> Vec<&Program> {
        self.list.iter().filter(|p| p.seat == seat).collect()
    }

    /// What woke Yuna for each program remembered, every seat's, in the order they started.
    pub fn wakes(&self) -> Vec<ProgramWakes> {
        self.list.iter().map(Program::wakes).collect()
    }

    /// Program `id` of `seat`, while it is remembered; none for another seat's.
    pub fn program(&self, seat: SeatId, id: u64) -> Option<&Program> {
        self.list
            .iter()
            .find(|program| program.id == id && program.seat == seat)
    }

    /// Starts a program on `seat`, whose clients connect through `socket`, and its X11 clients
    /// to `x11` when the seat has an X display, in its seat's home, under its seat's init, which
    /// the seat's first program starts, its output read by a source of `handle`'s loop into its
    /// log. Refused, with the reason, for an empty command, a variable that cannot be one,
    /// [`MAX_RUNNING`] programs whose tree runs already, all seats together, a home that cannot
    /// be made, an init that cannot start, `yuna-init` missing say, or a program that cannot
    /// start. Waits for the init's answer, [`yuna_process::ANSWER_BOUND`] at most, and for the
    /// init's start at a seat's first program.
    pub fn start(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        socket: &Path,
        x11: Option<&X11Display>,
        start: Start,
    ) -> Result<&Program, String> {
        let Some(program) = start.command.first() else {
            return Err("the command is empty: name a program".to_owned());
        };
        if program.is_empty() {
            return Err("the program's name is empty".to_owned());
        }
        if let Some(bad) = start
            .command
            .iter()
            .chain(start.env.values())
            .find(|text| text.contains('\0'))
        {
            return Err(format!("{} holds a NUL character", shown(bad)));
        }
        if let Some(bad) = start
            .env
            .keys()
            .find(|name| name.is_empty() || name.contains(['=', '\0']))
        {
            return Err(format!("{} cannot name a variable", shown(bad)));
        }
        // What the inits told since they last woke Yuna: a tree that ended frees its place.
        let seats: Vec<SeatId> = self.inits.keys().copied().collect();
        for seat in seats {
            self.read_init(handle, seat);
        }
        if self.trees_running() >= MAX_RUNNING {
            return Err(format!(
                "{MAX_RUNNING} programs run already: stop one first"
            ));
        }
        let home = if needs_home(&start.env) {
            let home = self.homes.seat_home(seat, &self.folder);
            Some(home.map_err(|e| format!("its seat's home cannot be made: {e}"))?)
        } else {
            None
        };
        // Taken first, so that a start that fails leaves no folder or log a later one would
        // find in its way.
        let id = self.next_id;
        self.next_id += 1;
        let runtime = self.folder.join("runtime").join(id.to_string());
        let log = self.folder.join("logs").join(format!("{id}.log"));
        let mut environment =
            program_environment(std::env::vars_os(), &runtime, socket, x11, seat, &start.env);
        if let Some(home) = &home {
            add_home_variables(&mut environment, home, &start.env);
        }
        add_accessibility_variables(&mut environment, start.accessibility.as_ref(), &start.env);
        let launched = self.launch(handle, seat, environment, &start, &runtime, &log);
        let (started, containment, log_state) = match launched {
            Ok(launched) => launched,
            Err(reason) => {
                let _ = fs::remove_file(&log);
                let _ = fs::remove_dir_all(&runtime);
                // An init that the failure ended is forgotten: the next program starts another.
                self.read_init(handle, seat);
                return Err(reason);
            }
        };
        let pid = started.pid.and_then(Pid::from_raw);
        tracing::info!(program = id, seat = seat.0, pid = ?pid, ?containment, command = ?start.command, "program started");
        if let Some(init) = self.inits.get_mut(&seat) {
            init.programs.insert(started.program, id);
        }
        self.list.push(Program {
            id,
            seat,
            pid,
            command: start.command,
            accessible: start.accessibility.is_some(),
            containment,
            end: None,
            log,
            protocol_error: None,
            started: Instant::now(),
            reaped: None,
            in_init: started.program,
            tree_runs: true,
            log_state,
            pace: Rc::new(Cell::new(Pace::Free)),
            pace_timer: None,
            pace_wakes: Rc::default(),
        });
        self.forget_oldest_ended(handle);
        // The reports kept while the init started it: its end, for a program that ended at
        // once. After the forgetting, which takes only programs that ended: this one is still
        // last.
        self.read_init(handle, seat);
        self.list
            .last()
            .ok_or_else(|| "the program was forgotten".to_owned())
    }

    /// Makes a program's runtime folder and log, starts it on `seat` with `environment`, through
    /// its seat's init, started first at the seat's first program, and reads its output into
    /// the log. Returns what the init started, how it contains it, and its log.
    fn launch(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        environment: BTreeMap<OsString, OsString>,
        start: &Start,
        runtime: &Path,
        log_path: &Path,
    ) -> Result<(Started, Containment, Rc<RefCell<ProgramLog>>), String> {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(runtime)
            .map_err(|e| format!("its runtime folder cannot be created: {e}"))?;
        let log = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(log_path)
            .map_err(|e| format!("its log cannot be created: {e}"))?;
        let (output_read, output_write) = pipe_with(PipeFlags::CLOEXEC)
            .map_err(|e| format!("its output's pipe cannot be created: {e}"))?;
        let argv: Vec<OsString> = start.command.iter().map(OsString::from).collect();
        let environment: Vec<(OsString, OsString)> = environment.into_iter().collect();
        let (keeps, in_the_way) = self.log_size();
        let init = self.init_of(handle, seat)?;
        let containment = init.seat.containment();
        let started = init
            .seat
            .spawn(&ProgramStart {
                argv: &argv,
                environment: &environment,
                cwd: start.cwd.as_deref(),
                stdout: output_write.as_fd(),
                stderr: output_write.as_fd(),
            })
            .map_err(|error| error.to_string())?;
        // Only now: a start that fails costs no program its log.
        for id in in_the_way {
            if let Some(index) = self.list.iter().position(|program| program.id == id) {
                self.forget(handle, index);
            }
        }
        // The program's guardian holds its copies of the pipe's write end: Yuna's own goes, so
        // that the log sees the end of the output once the program and its children close theirs.
        drop(output_write);
        let log_state = Rc::new(RefCell::new(ProgramLog::new(log, keeps)));
        if let Err(error) = watch_output(
            handle,
            Wake::of_seat(Source::ProgramOutput, seat),
            output_read,
            log_state.clone(),
            self.throttled.clone(),
        ) {
            tracing::warn!(%error, program = ?start.command[0], "a program's output cannot be read");
            log_state.borrow_mut().ended = true;
        }
        Ok((started, containment, log_state))
    }

    /// `seat`'s init, started at the seat's first program.
    fn init_of(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
    ) -> Result<&mut SeatInit, String> {
        match self.inits.entry(seat) {
            Entry::Occupied(init) => Ok(init.into_mut()),
            Entry::Vacant(vacant) => {
                let init = SeatInit::start(handle, seat, self.wanted, &self.woken)?;
                Ok(vacant.insert(init))
            }
        }
    }

    /// How many programs' trees run, all seats together: those of programs whose own process
    /// ended included, while a process they left runs under their guardian.
    fn trees_running(&self) -> usize {
        self.inits
            .values()
            .map(|init| init.seat.programs_alive())
            .sum()
    }

    /// Sends program `id` of `seat` SIGTERM, then SIGCONT, or SIGKILL when `force`, every process
    /// of its tree: those it started go too, even once it has ended itself, stopped ones, and
    /// those that left its group and its session, included. Its pace ends first. Refused for an
    /// unknown program, another seat's, and one whose whole tree has ended.
    pub fn stop(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        id: u64,
        force: bool,
    ) -> Result<(), String> {
        let program = self.program_mut(seat, id)?;
        unpace(handle, program);
        let signal = if force { Signal::KILL } else { Signal::TERM };
        self.signal_tree(handle, seat, id, signal)
    }

    /// Program `id` of `seat`; refused for an unknown program and for another seat's.
    fn program_mut(&mut self, seat: SeatId, id: u64) -> Result<&mut Program, String> {
        self.list
            .iter_mut()
            .find(|program| program.id == id && program.seat == seat)
            .ok_or_else(|| format!("no program {id} on seat {}", seat.0))
    }

    /// Sends `signal` to every process of program `id`'s tree, through its seat's init, and
    /// waits for the init's answer: after SIGTERM, SIGCONT too, as systemd does; for SIGSTOP,
    /// until every process is stopped; for SIGKILL, until none is left; within 2 s, and
    /// [`yuna_process::ANSWER_BOUND`] at most. Refused, with why, for an unknown program, another
    /// seat's, one whose whole tree has ended, and a signal that missed some processes.
    fn signal_tree(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        id: u64,
        signal: Signal,
    ) -> Result<(), String> {
        let program = self
            .program(seat, id)
            .ok_or_else(|| format!("no program {id} on seat {}", seat.0))?;
        let ended = || format!("program {id} has ended, and every process of its tree with it");
        if !program.tree_runs {
            return Err(ended());
        }
        let in_init = program.in_init;
        let Some(init) = self
            .inits
            .get_mut(&seat)
            .filter(|init| init.programs.get(&in_init) == Some(&id))
        else {
            return Err(ended());
        };
        let signalled = init.seat.signal_program(in_init, signal);
        // The reports kept meanwhile, and the init's end when the call ended it.
        self.read_init(handle, seat);
        signalled.map_err(|error| format!("program {id} cannot be signalled: {error}"))
    }

    /// The program of `seat` a client belongs to, `process` as it connected: the one whose tree
    /// its process was in, as the seat's init tells it in the round that accepted the client,
    /// while its pid was still its own; none for a process of a seat under no program, or of
    /// another seat. A process in no seat keeps the rule that came before the inits: the
    /// program that was its process, or above it, when it connected, alive then, so that its pid
    /// was its own; else the latest one started before that whose process group it was in. None
    /// for a client whose peer had exited before the accept, which has no lineage and no group,
    /// or of a program forgotten. The answer is read once: the server resolves each client in
    /// the round that accepted it (`Server::resolve_arrivals`), and keeps it.
    pub fn program_of(&self, seat: SeatId, process: &ClientProcess) -> Option<u64> {
        if let (Some(pid), Identity::Exact | Identity::Inexact) = (process.pid, process.identity) {
            for (&owner, init) in &self.inits {
                match init.seat.member(pid) {
                    Some(Member::Program(in_init) | Member::Guardian(in_init)) => {
                        let id = init.programs.get(&in_init).copied();
                        return id.filter(|&id| owner == seat && self.program(seat, id).is_some());
                    }
                    Some(Member::Init | Member::NoProgram) => return None,
                    None => {}
                }
            }
        }
        let at = process.connected_at;
        let before = |program: &&Program| program.seat == seat && program.started <= at;
        let pid = |program: &Program| program.pid.map(|pid| pid.as_raw_nonzero().get());
        self.list
            .iter()
            .filter(before)
            .filter(|program| program.reaped.is_none_or(|reaped| reaped > at))
            .find(|program| pid(program).is_some_and(|pid| process.lineage.contains(&pid)))
            .or_else(|| {
                self.list
                    .iter()
                    .filter(before)
                    .rfind(|program| pid(program).is_some() && process.group == pid(program))
            })
            .map(|program| program.id)
    }

    /// Records `error` as the last protocol error of program `id`, a client of its was ended
    /// for.
    pub fn note_protocol_error(&mut self, id: u64, error: ProtocolError) {
        if let Some(program) = self.list.iter_mut().find(|program| program.id == id) {
            program.protocol_error = Some(error);
        }
    }

    /// Reaps every child that ended, the seats' inits, orphans Yuna adopted, the buses' daemons
    /// and Xwaylands alike, without waiting. Gives `not_an_init` the pid and status of every
    /// child but a seat's init, so that the compositor learns how an Xwayland ended, which this
    /// reaping took before its own wait on it could. Run when SIGCHLD has come. A seat's init
    /// that ended is logged; its programs are told ended once its own source is read
    /// ([`Programs::service`]).
    pub fn reap(&mut self, mut not_an_init: impl FnMut(Pid, WaitStatus)) {
        reap_children(|pid, status| {
            let raw = pid.as_raw_nonzero().get();
            match self
                .inits
                .iter()
                .find(|(_, init)| init.seat.first_pid() == raw)
            {
                Some((seat, _)) => {
                    tracing::warn!(seat = seat.0, end = ?End::of(status), "a seat's init ended");
                }
                None => not_an_init(pid, status),
            }
        });
    }

    /// What the round's end does for the programs: sends the stops and continues the slowed
    /// programs' timers made due, then reads, without waiting, what the inits that woke Yuna
    /// told: the programs and the trees that ended. An init that ended is forgotten, every
    /// program it ran told ended; the seat's next program starts another.
    pub fn service(&mut self, handle: &LoopHandle<'static, State>) {
        self.send_pace_steps(handle);
        let mut woken = std::mem::take(&mut *self.woken.borrow_mut());
        woken.sort_by_key(|seat| seat.0);
        woken.dedup();
        for seat in woken {
            self.read_init(handle, seat);
        }
    }

    /// The programs whose own process ended since the last call, with their seats: what the
    /// events tell.
    pub fn take_exits(&mut self) -> Vec<(SeatId, u64, End)> {
        std::mem::take(&mut self.exits)
    }

    /// Reads what `seat`'s init told, without waiting, into its programs. An init that has
    /// ended, or that sent what it should not, which ends it, is forgotten, every program it ran
    /// told ended, its end unknown where its guardian said nothing.
    fn read_init(&mut self, handle: &LoopHandle<'static, State>, seat: SeatId) {
        let Some(init) = self.inits.get_mut(&seat) else {
            return;
        };
        let mut reports = init.seat.read_reports().unwrap_or_else(|error| {
            tracing::warn!(seat = seat.0, %error, "a seat's init failed: it is ended");
            Vec::new()
        });
        let ended = init.seat.ended();
        if ended.is_some() {
            // Its programs told ended: those its failure kept, and those it ended.
            reports.extend(init.seat.read_reports().unwrap_or_default());
        } else if init.seat.reports_closed() {
            // Its socket's end of file would wake Yuna at each round until its first process
            // ends, which that process's pidfd tells.
            init.stop_reading(handle);
        }
        self.take_reports(handle, seat, reports);
        if let Some(end) = ended {
            tracing::warn!(
                seat = seat.0,
                ?end,
                "a seat's init has ended: its programs are told ended, and its next program \
                 starts another"
            );
            if let Some(init) = self.inits.remove(&seat) {
                init.forget(handle);
            }
        }
    }

    /// Records what `seat`'s init reported of its programs: a program's own end, which the
    /// events tell, and its tree's, which ends its pace.
    fn take_reports(
        &mut self,
        handle: &LoopHandle<'static, State>,
        seat: SeatId,
        reports: Vec<Report>,
    ) {
        for report in reports {
            match report {
                Report::ProgramEnded { program, end } => {
                    let id = self
                        .inits
                        .get(&seat)
                        .and_then(|init| init.programs.get(&program).copied());
                    let Some(entry) = id.and_then(|id| {
                        self.list
                            .iter_mut()
                            .find(|entry| entry.id == id && entry.end.is_none())
                    }) else {
                        continue;
                    };
                    tracing::info!(program = entry.id, ?end, "program ended");
                    entry.end = Some(end);
                    entry.reaped = Some(Instant::now());
                    self.exits.push((seat, entry.id, end));
                }
                Report::TreeEnded { program } => {
                    let id = self
                        .inits
                        .get_mut(&seat)
                        .and_then(|init| init.programs.remove(&program));
                    if let Some(entry) =
                        id.and_then(|id| self.list.iter_mut().find(|entry| entry.id == id))
                    {
                        entry.tree_runs = false;
                        unpace(handle, entry);
                    }
                }
            }
        }
    }

    /// Whether an output source waits for the end of a [`THROTTLE`].
    pub fn has_throttled(&self) -> bool {
        !self.throttled.borrow().is_empty()
    }

    /// Lets the output sources that waited for a [`THROTTLE`] read again.
    pub fn resume_throttled(&self, handle: &LoopHandle<'static, State>) {
        for source in self.throttled.borrow_mut().drain(..) {
            if let Some(token) = source.get() {
                let _ = handle.enable(&token);
            }
        }
    }

    /// Every process of `seat`'s programs that lives now, as Yuna sees it, its init and its
    /// guardians apart, read in `/proc` once: what its closing ends. None before its first
    /// program.
    pub fn seat_processes(&self, seat: SeatId) -> Vec<Process> {
        self.inits
            .get(&seat)
            .map(|init| init.seat.processes())
            .unwrap_or_default()
    }

    /// Sends every process of `seat`'s programs SIGTERM, then SIGCONT, through its init
    /// ([`SeatSignal::Terminate`]): in namespace mode at once, in tree mode within 2 s. The
    /// guardians ignore it, and tell their programs' ends.
    pub fn terminate_seat(&mut self, handle: &LoopHandle<'static, State>, seat: SeatId) {
        let Some(init) = self.inits.get_mut(&seat) else {
            return;
        };
        if let Err(error) = init.seat.signal_seat(SeatSignal::Terminate) {
            tracing::warn!(seat = seat.0, %error, "a seat's programs were not all terminated");
        }
        self.read_init(handle, seat);
    }

    /// Whether a process of `seat` runs, its init and its guardians apart: a process of a
    /// program's tree, as its init last told, or one under no program, left by a guardian killed
    /// directly, read in `/proc` ([`yuna_process::Seat::processes`]), so that it gets its
    /// [`END_GRACE`] after SIGTERM as a program's do.
    pub fn seat_runs(&self, seat: SeatId) -> bool {
        self.inits
            .get(&seat)
            .is_some_and(|init| init.seat.programs_alive() > 0 || !init.seat.processes().is_empty())
    }

    /// Ends `seat`'s init, and with it every process of the seat, SIGKILL, within its bounds
    /// (`Seat::kill`): in namespace mode, once the kernel has ended the whole namespace, a
    /// second at most. Its programs are told ended.
    pub fn end_seat(&mut self, handle: &LoopHandle<'static, State>, seat: SeatId) {
        let Some(init) = self.inits.get_mut(&seat) else {
            return;
        };
        init.seat.kill();
        let reports = init.seat.read_reports().unwrap_or_default();
        self.take_reports(handle, seat, reports);
        if let Some(init) = self.inits.remove(&seat) {
            init.end(handle);
        }
    }

    /// Whether a process runs on any seat, as [`Programs::seat_runs`] reads each.
    pub fn any_seat_runs(&self) -> bool {
        self.inits.keys().any(|&seat| self.seat_runs(seat))
    }

    /// How `seat`'s programs are contained, once its first program has started its init; none
    /// before, and once its init has ended until its next program starts another.
    pub fn seat_containment(&self, seat: SeatId) -> Option<Containment> {
        self.inits.get(&seat).map(|init| init.seat.containment())
    }

    /// The seats that have an init: those that started a program, until they close.
    pub fn seats_with_init(&self) -> Vec<SeatId> {
        self.inits.keys().copied().collect()
    }

    /// The pid of each seat's init's first process, Yuna's child, while it has not exited: what
    /// Yuna's walks of the processes under it leave apart, with their trees. One that has exited
    /// is left out: [`Programs::reap`]'s reaping of every child (`waitpid(-1)`) may have taken
    /// it before its seat is forgotten, at the round's end, and its pid be another's by then.
    pub fn init_roots(&self) -> Vec<i32> {
        self.inits
            .values()
            .filter(|init| !has_exited(init.seat.init_pidfd()).unwrap_or(true))
            .map(|init| init.seat.first_pid())
            .collect()
    }

    /// Forgets the programs of `seat`, which closed, and deletes their logs and runtime
    /// folders, and the seat's home. Their pace has ended already ([`Programs::unpace_seat`]),
    /// and their init too ([`Programs::end_seat`]).
    pub fn forget_seat(&mut self, seat: SeatId) {
        self.homes.remove_seat(seat);
        let folder = self.folder.clone();
        self.list.retain(|program| {
            let kept = program.seat != seat;
            if !kept {
                let _ = fs::remove_file(&program.log);
                let _ = fs::remove_dir_all(folder.join("runtime").join(program.id.to_string()));
            }
            kept
        });
    }

    /// Removes the seats' homes and the folder of logs and runtime folders, once every program
    /// has ended.
    pub fn remove_folder(self) {
        self.homes.remove();
        remove_folder(&self.folder);
    }

    /// Forgets the oldest programs that ended while more than [`MAX_KEPT`] are remembered, and
    /// deletes their logs and runtime folders. A program is forgotten once its own process has
    /// ended, a tree it left included: that tree, which no call can name any more, keeps its
    /// place among the [`MAX_RUNNING`] until it ends or its seat closes, and is left to run as
    /// it likes, continued if it was paced.
    fn forget_oldest_ended(&mut self, handle: &LoopHandle<'static, State>) {
        while self.list.len() > MAX_KEPT {
            let Some(index) = self.list.iter().position(|p| p.end.is_some()) else {
                return;
            };
            self.forget(handle, index);
        }
    }

    /// Forgets the program at `index` of the list, which has ended, as
    /// [`Programs::forget_oldest_ended`] says. A tree it left may still write: its log's file,
    /// which no call can read any more, is emptied, and what comes next is dropped.
    fn forget(&mut self, handle: &LoopHandle<'static, State>, index: usize) {
        let mut program = self.list.remove(index);
        if program.pace() != Pace::Free {
            unpace(handle, &mut program);
            if let Some(init) = self.inits.get_mut(&program.seat) {
                let _ = init.seat.send_program_signal(program.in_init, Signal::CONT);
            }
        }
        program.log_state.borrow_mut().abandon();
        let _ = fs::remove_file(&program.log);
        let _ = fs::remove_dir_all(self.folder.join("runtime").join(program.id.to_string()));
    }

    /// How much a new program's log keeps, and the programs to forget for it: whole while the logs
    /// fit [`LOGS_SHARE`] with it, the oldest programs that ended with a longer log than a small one
    /// forgotten to make room; small when that would not be enough, and then none is forgotten. One
    /// whose output goes on, in a tree it left, stays: an agent may be reading it.
    fn log_size(&self) -> (LogSize, Vec<u64>) {
        let mut taken: u64 = self
            .list
            .iter()
            .map(|program| program.log_state.borrow().may_take())
            .sum();
        let mut in_the_way = Vec::new();
        let mut ended = self.list.iter().filter(|program| program.end.is_some());
        while taken + LogSize::Whole.most() > LOGS_SHARE {
            let Some(program) = ended.next() else {
                return (LogSize::Small, Vec::new());
            };
            let log = program.log_state.borrow();
            if log.ended && log.kept() > LogSize::Small.most() {
                taken -= log.may_take();
                in_the_way.push(program.id);
            }
        }
        (LogSize::Whole, in_the_way)
    }
}
