//! A seat's programs, contained under an init of their own, `yuna-init`
//! ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
//! [ADR-0175](../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)): Yuna's
//! side, a [`Seat`], which starts the init, asks it for programs and signals, reads its reports,
//! and tells which processes are the seat's.
//!
//! The init's side is `init.rs` and `guardian.rs`; their messages, `protocol.rs`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::marker::PhantomData;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::Signal;

use crate::child::{Setup, spawn_part};
use crate::process::{
    End, REAP_BOUND, has_exited, kill, kill_and_reap, pid_of_pidfd, reap, stat_of, wait_exited,
};
use crate::protocol::{
    self, HELLO, HELLO_PREFIX, Incoming, Message, REPORT_MAX, Received, SpawnRequest,
};
use crate::signals::PARENT_DEATH_SIGNAL;
use crate::tree::{
    Finish, Process, TREE_SIGNAL_BOUND, living_under, living_under_by_scan, signal_tree,
};

/// The name of the init's executable, beside Yuna's own.
pub const INIT_EXECUTABLE: &str = "yuna-init";

/// How long a seat's start waits, at most, for its init's hello and its readiness, namespaces
/// made: generous, for a machine under load.
pub const START_BOUND: Duration = Duration::from_secs(5);

/// How long a request waits, at most, for its answer: a spawn's, or a signal's, which the init's
/// own walks bound at 2 s. An init that does not answer within it is ended with its seat.
pub const ANSWER_BOUND: Duration = Duration::from_secs(5);

/// How many reports a seat keeps that its caller has not read, at most: those that came while a
/// request waited for its answer. Past it the seat is ended: its caller does not read them.
pub const MAX_UNREAD_REPORTS: usize = 1024;

/// How many processes a membership's walk up the parents follows, at most.
const MAX_MEMBER_DEPTH: usize = 256;

/// Why the kernel refused a seat's namespaces, once it has in this process: the kernel's answer,
/// which the process's later seats take without asking again.
static NAMESPACES_REFUSED: OnceLock<String> = OnceLock::new();

/// How a seat's programs are contained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Containment {
    /// In new user, PID and mount namespaces, under the init as their pid 1: when the init dies,
    /// the kernel ends every process of the namespace.
    Namespace,
    /// Under the init and their guardians, subreapers, without namespaces: what the kernel's
    /// refusal leaves, or what a test asks for.
    Tree,
}

/// A program to start: what it runs, exactly its environment, its folder, and where its output
/// and its errors go. Its standard input is `/dev/null`.
#[derive(Debug, Clone, Copy)]
pub struct ProgramStart<'a> {
    /// The program, then its arguments: never empty. The program is found on the `PATH` of
    /// `environment` when it names no folder.
    pub argv: &'a [OsString],
    /// The program's whole environment: nothing else is added, nothing of Yuna's is kept.
    pub environment: &'a [(OsString, OsString)],
    /// Its folder; none for Yuna's, as it was when the seat started.
    pub cwd: Option<&'a Path>,
    /// Its standard output.
    pub stdout: BorrowedFd<'a>,
    /// Its standard error.
    pub stderr: BorrowedFd<'a>,
}

/// A program started: its id in its seat, which its reports name, and its pid as Yuna sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    /// The program's id in its seat.
    pub program: u64,
    /// Its process's pid in Yuna's PID namespace, never the seat's; none when the program had
    /// ended and been reaped already, its guardian killed (by a program's `kill -9 -1`, say)
    /// before Yuna read its pid. Its reports say how it ended.
    pub pid: Option<i32>,
}

/// A signal to every process of a seat but its init: the ending signals alone. A seat-wide
/// SIGSTOP would stop the guardians: a program is frozen alone ([`Seat::signal_program`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatSignal {
    /// SIGTERM, then SIGCONT, so that a stopped process acts on it. The guardians ignore it,
    /// and report their programs' ends.
    Terminate,
    /// SIGKILL: the seat ends, as [`Seat::kill`] ends it.
    Kill,
}

/// What a seat says of its programs as they end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// The program's own process ended; processes it left may still run, under its guardian.
    ProgramEnded {
        /// The program's id.
        program: u64,
        /// How it ended; [`End::Unknown`] when its guardian was killed first.
        end: End,
    },
    /// No process is left of the program: its guardian has ended. It no longer counts among the
    /// seat's programs.
    TreeEnded {
        /// The program's id.
        program: u64,
    },
}

/// Which part of a seat a process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Member {
    /// The seat's init: its first process, or its namespace's pid 1.
    Init,
    /// A program's guardian.
    Guardian(u64),
    /// A process of a program's tree, under its guardian.
    Program(u64),
    /// A process in the seat under no program: one a program left when its guardian was
    /// killed, which the init adopted.
    NoProgram,
}

/// A program the seat runs, as Yuna knows it.
#[derive(Debug)]
struct Program {
    id: u64,
    /// Its guardian's pid as Yuna sees it, none when the guardian had been reaped already, and
    /// a pidfd that names it.
    guardian_pid: Option<i32>,
    guardian: OwnedFd,
    ended: bool,
}

/// A seat's programs under their init: started by [`Seat::start`], ended by [`Seat::kill`] or
/// when dropped, and with Yuna, however Yuna ends.
///
/// The init's parent-death signal follows the *thread* that started the seat: a seat is started
/// from a thread that lives as long as it, Yuna's state thread, and stays there (it is not
/// `Send`). Started from a thread that then ends, it is ended.
///
/// Its calls never wait but for the bounds they state ([`START_BOUND`], [`ANSWER_BOUND`], and a
/// second to reap its init), and it starts no thread and owns no event loop: its caller watches
/// [`Seat::reports`] and [`Seat::init_pidfd`] in its own loop, and reads the reports with
/// [`Seat::read_reports`], which never waits. A call that waits for an answer keeps the reports
/// that came meanwhile for the next [`Seat::read_reports`]: the caller reads them after it, the
/// socket being drained already.
///
/// A malformed or oversized message from the init, or an init that does not answer within its
/// bound, ends the seat, and the call returns the error: never a panic.
pub struct Seat {
    /// The init's executable, named in errors.
    init_path: PathBuf,
    containment: Containment,
    /// Why the namespaces were refused, when they were asked for.
    refusal: Option<String>,
    socket: OwnedFd,
    /// The write end of the pipe the first process checks Yuna's life by, held for the seat's
    /// life: when it closes, the init ends.
    _life: OwnedFd,
    /// The seat's first process, Yuna's child: its pidfd, and its pid.
    first: OwnedFd,
    first_pid: i32,
    /// In namespace mode, the namespace's pid 1: its pidfd, its pid as Yuna sees it, and its PID
    /// namespace's device and inode.
    pid_one: Option<(OwnedFd, i32, (u64, u64))>,
    programs: Vec<Program>,
    next_program: u64,
    next_request: u64,
    unread: VecDeque<Report>,
    buffer: Vec<u8>,
    /// The init has ended, or the seat was ended.
    ended: bool,
    killed: bool,
    /// Not `Send`: the init's parent-death signal follows the thread that started it.
    _thread: PhantomData<*const ()>,
}

/// The path of `yuna-init` beside the running executable; an error naming that path when no file
/// is there.
pub fn init_beside_current_exe() -> io::Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let path = executable
        .parent()
        .map(|folder| folder.join(INIT_EXECUTABLE))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} has no folder", executable.display()),
            )
        })?;
    check_init(&path)?;
    Ok(path)
}

/// An error naming `path` when no executable file is there.
fn check_init(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("yuna-init at {} is not a file", path.display()),
        )),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!(
                "yuna-init is not at {}: {error}; it is built and installed beside Yuna",
                path.display()
            ),
        )),
    }
}

/// Why an attempt to start a seat failed.
enum Attempt {
    /// The kernel refused the namespaces, for this reason, lasting or not: tree mode may do.
    Refused(String, bool),
    Failed(io::Error),
}

impl From<io::Error> for Attempt {
    fn from(error: io::Error) -> Attempt {
        Attempt::Failed(error)
    }
}

/// The seat's first process while it starts: killed and reaped, within a bound, if the start
/// fails before its pidfd came.
struct Starting(Option<Child>);

impl Drop for Starting {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            match child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                // Reaped, or reaped by another already.
                _ => return,
            }
        }
        tracing::warn!("a seat's init that failed to start was not reaped within a second");
    }
}

impl Seat {
    /// Starts a seat whose init is `yuna-init` beside the running executable, contained as
    /// `wanted`; in tree mode if the kernel refuses the namespaces, which [`Seat::containment`]
    /// and [`Seat::refusal`] then say.
    pub fn start(wanted: Containment) -> io::Result<Seat> {
        Seat::start_with_init(&init_beside_current_exe()?, wanted)
    }

    /// Starts a seat whose init is the `yuna-init` at `init`, as [`Seat::start`] does. An init
    /// missing, of another build, or that does not answer within [`START_BOUND`] is refused,
    /// with its reason.
    ///
    /// The kernel's policy refusing the namespaces (EPERM, EACCES, EINVAL, ENOSYS) is remembered
    /// for the process's life: the next seats asked in namespace mode start in tree mode at
    /// once, with the same reason, and the refusal is logged once. A refusal that may not last,
    /// a limit reached (ENOSPC, EUSERS) or a fork refused for a moment (EAGAIN, ENOMEM), puts
    /// this seat alone in tree mode, with a warning: the next seat tries the namespaces again.
    pub fn start_with_init(init: &Path, wanted: Containment) -> io::Result<Seat> {
        check_init(init)?;
        let known_refusal = match wanted {
            Containment::Namespace => NAMESPACES_REFUSED.get(),
            Containment::Tree => None,
        };
        let first_try = match known_refusal {
            Some(_) => Containment::Tree,
            None => wanted,
        };
        let reason = match Seat::attempt(init, first_try) {
            Ok(mut seat) => {
                seat.refusal = known_refusal.cloned();
                return Ok(seat);
            }
            Err(Attempt::Refused(reason, lasting)) => (reason, lasting),
            Err(Attempt::Failed(error)) => return Err(error),
        };
        let (reason, lasting) = reason;
        if !lasting {
            tracing::warn!(
                %reason,
                "a seat's namespaces could not be made for now: this seat runs in tree mode, the \
                 next one tries them again"
            );
        } else if NAMESPACES_REFUSED.set(reason.clone()).is_ok() {
            tracing::warn!(
                %reason,
                "the kernel refuses a seat's namespaces: this process's seats run in tree mode, \
                 without their own /proc, and an init killed at the same time as Yuna leaves its \
                 programs running"
            );
        }
        match Seat::attempt(init, Containment::Tree) {
            Ok(mut seat) => {
                seat.refusal = Some(reason);
                Ok(seat)
            }
            Err(Attempt::Refused(reason, _)) => Err(io::Error::other(format!(
                "yuna-init at {} refused tree mode: {reason}",
                init.display()
            ))),
            Err(Attempt::Failed(error)) => Err(error),
        }
    }

    /// Starts the init once, contained as `wanted`.
    fn attempt(init: &Path, wanted: Containment) -> Result<Seat, Attempt> {
        let named = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("yuna-init at {}: {error}", init.display()),
            )
        };
        let (socket, theirs) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .map_err(io::Error::from)?;
        let (life_read, life) = pipe_with(PipeFlags::CLOEXEC).map_err(io::Error::from)?;
        let (death_signal, mode) = match wanted {
            Containment::Namespace => (Signal::KILL, "namespace"),
            Containment::Tree => (PARENT_DEATH_SIGNAL, "tree"),
        };
        let child = spawn_part(
            init,
            "seat",
            &[theirs.as_fd(), life_read.as_fd()],
            &[mode],
            death_signal,
            Setup::LeaveYuna,
        )
        .map_err(|error| {
            named(io::Error::new(
                error.kind(),
                format!("it cannot start: {error}"),
            ))
        })?;
        drop((theirs, life_read));
        let mut starting = Starting(Some(child));
        let deadline = Instant::now() + START_BOUND;
        let mut buffer = vec![0; REPORT_MAX];

        // Its hello, which names its build, with a pidfd of the first process.
        let (length, mut descriptors) = receive_by(socket.as_fd(), &mut buffer, deadline)
            .map_err(|error| named(io::Error::new(error.kind(), format!("its hello: {error}"))))?;
        let hello = &buffer[..length];
        if !hello.starts_with(HELLO_PREFIX.as_bytes()) {
            return Err(named(io::Error::new(
                io::ErrorKind::InvalidData,
                "it is not yuna-init: its first message is not a hello",
            ))
            .into());
        }
        if hello != HELLO.as_bytes() {
            return Err(named(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "it is of another build, \"{}\", where Yuna is \"{HELLO}\": the two are built \
                     and installed together",
                    String::from_utf8_lossy(hello)
                ),
            ))
            .into());
        }
        let (Some(first), true) = (descriptors.pop(), descriptors.is_empty()) else {
            return Err(named(protocol::malformed("a hello without its pidfd")).into());
        };
        // The pidfd must name the process Yuna started, its child, unreaped so far, whose pid is
        // still its own: never another process's.
        let started_pid = starting.0.as_ref().map(|child| child.id().cast_signed());
        let first_pid = pid_of_pidfd(first.as_fd()).map_err(named)?;
        let Some(first_pid) = first_pid.filter(|&pid| Some(pid) == started_pid) else {
            return Err(named(protocol::malformed(format!(
                "its hello's pidfd is not of the process Yuna started: {first_pid:?}, where \
                 Yuna started {started_pid:?}"
            )))
            .into());
        };
        // Never reaped through `Child`, by its pid alone: from now on by its pidfd
        // ([`Seat::ended`]), or by the caller's reaping of every child, as `yuna mcp`'s
        // `waitpid(-1)` on SIGCHLD, which may come first; `Seat::ended` then finds it reaped, its
        // end unknown.
        if let Some(child) = starting.0.take() {
            drop(child);
        }

        // Its readiness, or the namespaces' refusal.
        let ending_first = |error: io::Error| {
            kill_and_reap(&first);
            named(error)
        };
        let (length, descriptors) =
            receive_by(socket.as_fd(), &mut buffer, deadline).map_err(|error| {
                ending_first(io::Error::new(error.kind(), format!("its start: {error}")))
            })?;
        let message = protocol::decode(&buffer[..length], &descriptors).map_err(&ending_first)?;
        let pid_one = match (message, wanted) {
            (
                Message::Ready {
                    containment: Containment::Tree,
                },
                Containment::Tree,
            ) => None,
            (
                Message::Ready {
                    containment: Containment::Namespace,
                },
                Containment::Namespace,
            ) => {
                let pidfd = descriptors.into_iter().next().ok_or_else(|| {
                    ending_first(protocol::malformed(
                        "a namespace's readiness without its pidfd",
                    ))
                })?;
                let pid = pid_of_pidfd(pidfd.as_fd())
                    .map_err(&ending_first)?
                    .ok_or_else(|| {
                        ending_first(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "its pid 1 ended as it started",
                        ))
                    })?;
                let namespace = fs::metadata(format!("/proc/{pid}/ns/pid"))
                    .map(|metadata| (metadata.dev(), metadata.ino()))
                    .map_err(|error| {
                        ending_first(io::Error::new(
                            error.kind(),
                            format!("its PID namespace cannot be read: {error}"),
                        ))
                    })?;
                Some((pidfd, pid, namespace))
            }
            (Message::Refused { reason, lasting }, Containment::Namespace) => {
                // It ends by itself once it has said why; killed in case, and reaped, within a
                // second.
                kill_and_reap(&first);
                return Err(Attempt::Refused(reason, lasting));
            }
            (message, _) => {
                return Err(ending_first(protocol::malformed(format!(
                    "{message:?} where its readiness belongs"
                )))
                .into());
            }
        };
        Ok(Seat {
            init_path: init.to_owned(),
            containment: wanted,
            refusal: None,
            socket,
            _life: life,
            first,
            first_pid,
            pid_one,
            programs: Vec::new(),
            next_program: 1,
            next_request: 1,
            unread: VecDeque::new(),
            buffer,
            ended: false,
            killed: false,
            _thread: PhantomData,
        })
    }

    /// How the seat's programs are contained.
    pub fn containment(&self) -> Containment {
        self.containment
    }

    /// Why the kernel refused the namespaces, when they were asked for and the seat runs in tree
    /// mode instead.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    /// The init's pid as Yuna sees it: the namespace's pid 1 in namespace mode, the seat's first
    /// process in tree mode.
    pub fn init_pid(&self) -> i32 {
        self.pid_one
            .as_ref()
            .map_or(self.first_pid, |&(_, pid, _)| pid)
    }

    /// The seat's first process's pid, Yuna's child: in tree mode, the init itself.
    pub fn first_pid(&self) -> i32 {
        self.first_pid
    }

    /// The socket the init's reports come on: readable when one waits, or when the init has
    /// ended. The caller watches it, then calls [`Seat::read_reports`].
    pub fn reports(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }

    /// A pidfd of the seat's first process, Yuna's child, which lives as long as the seat's init:
    /// readable once it has exited, then [`Seat::ended`] reaps it, unless the caller's reaping of
    /// every child took it first.
    pub fn init_pidfd(&self) -> BorrowedFd<'_> {
        self.first.as_fd()
    }

    /// Whether no report can come any more: the init has closed its socket, or the seat was
    /// ended. [`Seat::reports`] then reads as its end of file at once, again and again: its caller
    /// stops watching it, and waits for [`Seat::init_pidfd`].
    pub fn reports_closed(&self) -> bool {
        self.ended
    }

    /// How many programs the seat runs: those whose tree has not ended, the program's own process
    /// ended or not.
    pub fn programs_alive(&self) -> usize {
        self.programs.len()
    }

    /// Starts a program under a guardian of its own, and returns its id and its pid as Yuna sees
    /// it, once it runs: waits at most [`ANSWER_BOUND`] for the init's answer. A program that
    /// ended at once, its guardian killed before Yuna read its pid, has none, and its reports say
    /// how it ended. A program that cannot start, a request over its bound (128 KiB of
    /// arguments, environment and folder), a seat at its bound of programs (256), and a guardian
    /// killed before it answered are errors that leave the seat running.
    pub fn spawn(&mut self, start: &ProgramStart<'_>) -> io::Result<Started> {
        self.check_running()?;
        if start.argv.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a program to start needs its name",
            ));
        }
        let request = self.take_request();
        let program = self.next_program;
        let spawn = Message::Spawn(SpawnRequest {
            request,
            program,
            argv: start.argv.to_vec(),
            environment: start.environment.to_vec(),
            cwd: start.cwd.map(|cwd| cwd.as_os_str().to_owned()),
        });
        self.send(&spawn, &[start.stdout, start.stderr])?;
        self.next_program += 1;
        let (answer, descriptors) = self.wait_for_answer(request)?;
        match answer {
            Message::Started {
                program: started, ..
            } if started == program => {
                let [guardian, own]: [OwnedFd; 2] = descriptors.try_into().map_err(|_| {
                    self.end_with(protocol::malformed("a start without its pidfds"))
                })?;
                let pids = pid_of_pidfd(guardian.as_fd())
                    .and_then(|guardian_pid| Ok((guardian_pid, pid_of_pidfd(own.as_fd())?)));
                let (guardian_pid, pid) = pids.map_err(|error| self.end_with(error))?;
                // Its guardian reaps from now on: the pids are read. Unsent, it reaps at its bound.
                let _ = protocol::send(
                    self.socket.as_fd(),
                    &Message::Acknowledged { program },
                    &[],
                    false,
                );
                self.programs.push(Program {
                    id: program,
                    guardian_pid,
                    guardian,
                    ended: false,
                });
                Ok(Started { program, pid })
            }
            Message::Failed { reason, .. } => Err(io::Error::other(reason)),
            other => {
                Err(self.end_with(protocol::malformed(format!("{other:?} answering a spawn"))))
            }
        }
    }

    /// Sends `signal` to every process of program `program`'s tree, its guardian apart, through
    /// pidfds checked against the tree; SIGCONT follows SIGTERM. For SIGSTOP, returns once every
    /// one is stopped; for SIGKILL, once none is left; within 2 s, and at most [`ANSWER_BOUND`].
    /// An error says how many processes it missed, or that the program's tree has ended.
    pub fn signal_program(&mut self, program: u64, signal: Signal) -> io::Result<()> {
        self.check_running()?;
        let request = self.take_request();
        self.send(
            &Message::SignalProgram {
                request,
                program,
                signal,
            },
            &[],
        )?;
        self.signalled(request, signal, &format!("program {program}"))
    }

    /// Sends `signal` to every process of program `program`'s tree, as
    /// [`Seat::signal_program`] does, but asks for no answer and returns once the request is
    /// sent: what a slowed program's stops and continues use, so that each wakes its caller
    /// once, by its own timer. Its walks read the `children` files alone, never confirmed by the
    /// whole of `/proc`: a process they skip as its siblings end is caught by the program's next
    /// step. Nothing tells whether it reached the tree: a program whose tree
    /// has ended is passed over. A socket full, its init not reading for a moment, drops the
    /// request with a [`WouldBlock`](io::ErrorKind::WouldBlock) error and leaves the seat
    /// running: a slowed program's next step comes within a period, and ending every program of
    /// the seat for one missed step would be far worse. Any other error says that the seat has
    /// ended, or that its init could not take the request, which ends the seat.
    pub fn send_program_signal(&mut self, program: u64, signal: Signal) -> io::Result<()> {
        self.check_running()?;
        let message = Message::SignalProgramUnanswered { program, signal };
        match protocol::send(self.socket.as_fd(), &message, &[], false) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(error),
            Err(error) => Err(self.end_with(error)),
        }
    }

    /// Every process of the seat that lives now, its init and its programs' guardians apart, as
    /// Yuna sees them: the processes of its programs' trees, and those under no program. Read
    /// in `/proc` without waiting, as [`living_under`](crate::living_under) reads it, then from
    /// the whole of `/proc` when that shows none, as
    /// [`living_under_confirmed`](crate::living_under_confirmed) does: an empty answer holds
    /// every process that lived through the reading. As any reading of it, the answer may be
    /// stale by the time it is used, and a process forked as it reads may be missed. Empty once
    /// the seat has ended.
    pub fn processes(&self) -> Vec<Process> {
        if self.ended || has_exited(self.first.as_fd()).unwrap_or(true) {
            return Vec::new();
        }
        // The init's first process has not exited, so no reaping took it: its pid is its own, and
        // so is its tree as `/proc` shows it.
        let guardians: Vec<i32> = self
            .programs
            .iter()
            .filter_map(|program| program.guardian_pid)
            .collect();
        let apart =
            |process: &Process| process.pid == self.init_pid() || guardians.contains(&process.pid);
        let found: Vec<Process> = living_under(self.first_pid, &[])
            .into_iter()
            .filter(|process| !apart(process))
            .collect();
        if !found.is_empty() {
            return found;
        }
        // The init and the guardians alone: a `children` file may have skipped a process as its
        // siblings ended, and the closing that reads none ends the seat at once.
        living_under_by_scan(self.first_pid, &[])
            .into_iter()
            .filter(|process| !apart(process))
            .collect()
    }

    /// Sends an ending signal to every process of the seat, its init apart.
    /// [`SeatSignal::Terminate`]: in namespace mode the namespace's pid 1 sends SIGTERM, then
    /// SIGCONT, to every process of its namespace (`kill(-1)`); in tree mode the init sends them
    /// to its tree, as [`Seat::signal_program`] does, within 2 s and at most [`ANSWER_BOUND`].
    /// The guardians ignore them, and report their programs' ends. [`SeatSignal::Kill`] ends the
    /// seat, as [`Seat::kill`] does.
    pub fn signal_seat(&mut self, signal: SeatSignal) -> io::Result<()> {
        match signal {
            SeatSignal::Terminate => self.ask_seat_signal(Signal::TERM),
            SeatSignal::Kill => {
                self.kill();
                Ok(())
            }
        }
    }

    /// Asks the init to send `signal`, SIGTERM or SIGKILL, to every process of the seat.
    fn ask_seat_signal(&mut self, signal: Signal) -> io::Result<()> {
        self.check_running()?;
        let request = self.take_request();
        self.send(&Message::SignalSeat { request, signal }, &[])?;
        self.signalled(request, signal, "the seat")
    }

    /// The answer to a signal's request.
    fn signalled(&mut self, request: u64, signal: Signal, whose: &str) -> io::Result<()> {
        match self.wait_for_answer(request)?.0 {
            Message::Signalled { missed: 0, .. } => Ok(()),
            Message::Signalled { missed, .. } => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{missed} processes of {whose} were missed by {signal:?}"),
            )),
            Message::Failed { reason, .. } => Err(io::Error::other(reason)),
            other => {
                Err(self.end_with(protocol::malformed(format!("{other:?} answering a signal"))))
            }
        }
    }

    /// The reports that came since the last call, without waiting: those kept while a request
    /// waited for its answer, then those waiting on the socket. When the init has ended, every
    /// program it ran is reported ended. A malformed message ends the seat, and is the error:
    /// the reports read before it, and those of the programs it ended, are kept for the next
    /// call.
    pub fn read_reports(&mut self) -> io::Result<Vec<Report>> {
        let mut reports: Vec<Report> = self.unread.drain(..).collect();
        if let Err(error) = self.receive_reports(&mut reports) {
            let ended: Vec<Report> = self.unread.drain(..).collect();
            self.unread.extend(reports);
            self.unread.extend(ended);
            return Err(error);
        }
        reports.extend(self.unread.drain(..));
        Ok(reports)
    }

    /// Reads into `reports` every report waiting on the socket, until none is left or the init
    /// has ended; a malformed message ends the seat, and is the error.
    fn receive_reports(&mut self, reports: &mut Vec<Report>) -> io::Result<()> {
        while !self.ended {
            match protocol::receive(self.socket.as_fd(), &mut self.buffer, REPORT_MAX) {
                Ok(Incoming::Message(message, _)) => match self.take_report(&message) {
                    Some(report) => reports.push(report),
                    None => {
                        return Err(self.end_with(protocol::malformed(format!(
                            "{message:?} answering no request"
                        ))));
                    }
                },
                Ok(Incoming::Nothing) => break,
                Ok(Incoming::Closed) => self.init_ended(),
                Err(error) => return Err(self.end_with(error)),
            }
        }
        Ok(())
    }

    /// Reaps the seat's first process if it has exited, without waiting: how it ended, or none
    /// while it runs. Its exit ends the seat.
    pub fn ended(&mut self) -> Option<End> {
        let end = reap(self.first.as_fd())?;
        self.init_ended();
        self.killed = true;
        Some(end)
    }

    /// Ends the seat and every process of it. In tree mode, the init SIGKILLs its tree first, on
    /// request, waiting at most [`ANSWER_BOUND`]; an init that cannot be asked, one that failed
    /// or that has ended its socket, has its tree SIGKILLed by Yuna itself, through pidfds
    /// checked against the tree, within 2 s. Then the init gets SIGKILL through its pidfd, which
    /// in namespace mode ends the whole namespace: it waits at most a second ([`REAP_BOUND`])
    /// for the namespace's pid 1 to end, which comes once the kernel has ended every other
    /// process of it. The seat's first process is then reaped within a second. Every program
    /// still counted is reported ended by the next [`Seat::read_reports`].
    pub fn kill(&mut self) {
        if self.killed {
            return;
        }
        if self.containment == Containment::Tree {
            let asked = !self.ended && self.ask_seat_signal(Signal::KILL).is_ok();
            // An init that failed to answer was ended already, its tree with it.
            if self.killed {
                return;
            }
            if !asked {
                self.kill_tree_under_the_init();
            }
        }
        if let Some((pid_one, _, _)) = &self.pid_one {
            kill(pid_one);
            if !wait_exited(pid_one.as_fd(), REAP_BOUND) {
                tracing::warn!(
                    bound_ms = REAP_BOUND.as_millis(),
                    "a seat's namespace was not empty within its bound: processes of it may \
                     outlive its end for a while"
                );
            }
        }
        kill_and_reap(&self.first);
        self.init_ended();
        self.killed = true;
    }

    /// SIGKILLs every process under the tree-mode init, the init apart, through pidfds checked
    /// against the tree, as the init would: what ends a seat whose init cannot be asked. Only
    /// while the init has not exited: its pid is its own until Yuna reaps it, so the walk never
    /// follows another process's.
    fn kill_tree_under_the_init(&self) {
        if has_exited(self.first.as_fd()).unwrap_or(true) {
            return;
        }
        let missed = signal_tree(
            self.first_pid,
            Signal::KILL,
            Instant::now() + TREE_SIGNAL_BOUND,
            Finish::Confirmed,
        );
        if missed > 0 {
            tracing::warn!(missed, "processes of a seat that failed outlived its end");
        }
    }

    /// Which part of the seat process `pid`, as Yuna sees it, is, if it is the seat's: one under
    /// its init, and in namespace mode any process of the seat's PID namespace too. A process is
    /// a program's when it is under that program's guardian, a namespace nested in the seat's
    /// included, as bwrap, Flatpak, Chromium's sandbox or Steam's pressure-vessel make. As any
    /// reading of `/proc`, the answer may be stale by the time it is used: a process may end,
    /// and its pid be another's.
    pub fn member(&self, pid: i32) -> Option<Member> {
        if pid <= 0 {
            return None;
        }
        // The init's pids name it only while it lives: once ended, another process may have
        // taken either, and would be claimed as the seat's.
        let first_alive = !has_exited(self.first.as_fd()).unwrap_or(true);
        let pid_one_alive = match &self.pid_one {
            Some((pid_one, _, _)) => !has_exited(pid_one.as_fd()).unwrap_or(true),
            None => first_alive,
        };
        if (pid == self.first_pid && first_alive) || (pid == self.init_pid() && pid_one_alive) {
            return Some(Member::Init);
        }
        // In the seat's own namespace, the process is the seat's whatever the walk finds. In
        // another, it may be in one nested in the seat's: the walk up its parents decides, as it
        // does in tree mode, a seat's processes all being under its init.
        let in_namespace = self.pid_one.as_ref().is_some_and(|(_, _, namespace)| {
            fs::metadata(format!("/proc/{pid}/ns/pid"))
                .is_ok_and(|metadata| (metadata.dev(), metadata.ino()) == *namespace)
        });
        let yuna = rustix::process::getpid().as_raw_nonzero().get();
        let mut current = pid;
        for _ in 0..MAX_MEMBER_DEPTH {
            if let Some(program) = self.programs.iter().find(|program| {
                program.guardian_pid == Some(current)
                    && !has_exited(program.guardian.as_fd()).unwrap_or(true)
            }) {
                return Some(if current == pid {
                    Member::Guardian(program.id)
                } else {
                    Member::Program(program.id)
                });
            }
            if current == self.init_pid() && pid_one_alive {
                return Some(Member::NoProgram);
            }
            match stat_of(current) {
                // No process above Yuna is a seat's.
                Some(stat) if stat.parent > 0 && stat.parent != yuna => current = stat.parent,
                _ => break,
            }
        }
        // In its namespace, under no program the walk could find.
        in_namespace.then_some(Member::NoProgram)
    }

    fn check_running(&self) -> io::Result<()> {
        if self.ended {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("the seat's init, {}, has ended", self.init_path.display()),
            ));
        }
        Ok(())
    }

    fn take_request(&mut self) -> u64 {
        let request = self.next_request;
        self.next_request += 1;
        request
    }

    /// Sends `message` to the init without waiting: a socket full is an error, the init not
    /// reading its requests.
    fn send(&mut self, message: &Message, descriptors: &[BorrowedFd<'_>]) -> io::Result<()> {
        match protocol::send(self.socket.as_fd(), message, descriptors, false) {
            Ok(()) => Ok(()),
            // Over its bound: refused before it was sent, the seat unharmed.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Err(error),
            Err(error) => Err(self.end_with(error)),
        }
    }

    /// Waits at most [`ANSWER_BOUND`] for the answer to `request`, keeping the reports that come
    /// meanwhile.
    fn wait_for_answer(&mut self, request: u64) -> io::Result<(Message, Vec<OwnedFd>)> {
        let deadline = Instant::now() + ANSWER_BOUND;
        loop {
            match protocol::receive(self.socket.as_fd(), &mut self.buffer, REPORT_MAX) {
                Ok(Incoming::Message(message, descriptors)) => {
                    if message.answers() == Some(request) {
                        return Ok((message, descriptors));
                    }
                    let Some(report) = self.take_report(&message) else {
                        return Err(self.end_with(protocol::malformed(format!(
                            "{message:?} answering no request"
                        ))));
                    };
                    if self.unread.len() >= MAX_UNREAD_REPORTS {
                        return Err(self.end_with(io::Error::other(format!(
                            "more than {MAX_UNREAD_REPORTS} reports unread: the seat's caller \
                             does not read them"
                        ))));
                    }
                    self.unread.push_back(report);
                }
                Ok(Incoming::Nothing) => {
                    if !wait_readable(self.socket.as_fd(), deadline) {
                        return Err(self.end_with(io::Error::new(
                            io::ErrorKind::TimedOut,
                            format!(
                                "the seat's init did not answer within {} s",
                                ANSWER_BOUND.as_secs()
                            ),
                        )));
                    }
                }
                Ok(Incoming::Closed) => {
                    self.init_ended();
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "the seat's init has ended",
                    ));
                }
                Err(error) => return Err(self.end_with(error)),
            }
        }
    }

    /// The report `message` is, its program's state changed; none for a message that is no
    /// report.
    fn take_report(&mut self, message: &Message) -> Option<Report> {
        match *message {
            Message::ProgramEnded { program, end } => {
                if let Some(entry) = self.programs.iter_mut().find(|entry| entry.id == program) {
                    entry.ended = true;
                }
                Some(Report::ProgramEnded { program, end })
            }
            Message::TreeEnded { program } => {
                self.programs.retain(|entry| entry.id != program);
                Some(Report::TreeEnded { program })
            }
            _ => None,
        }
    }

    /// The init has ended, or the seat is being ended: every program still counted is reported
    /// ended, its own process with an unknown end if its guardian said nothing.
    fn init_ended(&mut self) {
        self.ended = true;
        for program in std::mem::take(&mut self.programs) {
            if !program.ended {
                self.unread.push_back(Report::ProgramEnded {
                    program: program.id,
                    end: End::Unknown,
                });
            }
            self.unread.push_back(Report::TreeEnded {
                program: program.id,
            });
        }
    }

    /// Ends the seat for `error`, which it returns: what a malformed message or an init that
    /// does not answer does.
    fn end_with(&mut self, error: io::Error) -> io::Error {
        tracing::warn!(%error, "a seat's init failed: the seat is ended");
        self.ended = true;
        self.kill();
        error
    }
}

impl std::fmt::Debug for Seat {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Seat")
            .field("containment", &self.containment)
            .field("refusal", &self.refusal)
            .field("first_pid", &self.first_pid)
            .field("init_pid", &self.init_pid())
            .field("programs", &self.programs.len())
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Reads one record from `socket` into `buffer`, waiting until `deadline` at most.
fn receive_by(
    socket: BorrowedFd<'_>,
    buffer: &mut [u8],
    deadline: Instant,
) -> io::Result<(usize, Vec<OwnedFd>)> {
    loop {
        match protocol::receive_record(socket, buffer, REPORT_MAX)? {
            Received::Record(length, descriptors) => return Ok((length, descriptors)),
            Received::Closed => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "it ended before it said it",
                ));
            }
            Received::Nothing => {
                if !wait_readable(socket, deadline) {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("it did not come within {} s", START_BOUND.as_secs()),
                    ));
                }
            }
        }
    }
}

/// Waits until `socket` is readable or `deadline` has passed: whether it is readable.
fn wait_readable(socket: BorrowedFd<'_>, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let Ok(timeout) = Timespec::try_from(left) else {
            return false;
        };
        let mut fds = [PollFd::from_borrowed_fd(socket, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(ready) if ready > 0 => return true,
            Ok(_) | Err(Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}
