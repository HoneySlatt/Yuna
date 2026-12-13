//! `yuna-init`, a seat's init: what its processes do once executed, a program's guardian apart
//! (`guardian.rs`) ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
//! [ADR-0175](../../../docs/adr/0175-yuna-process-and-its-second-executable-yuna-init.md)).
//!
//! # Its processes
//!
//! - **The seat's first process**, which Yuna starts (`yuna-init seat <socket> <life> <mode>`):
//!   it sends its hello, then, in tree mode, is the seat's init itself, a subreaper. In namespace
//!   mode it makes new user, PID and mount namespaces, its uid and gid mapped to themselves, then
//!   starts the namespace's pid 1 and waits for its end, which it takes as its own. Any step the
//!   kernel refuses is reported (`Refused`) and ends it: Yuna starts the seat again in tree mode,
//!   in a process the refused namespaces never touched.
//! - **The namespace's pid 1** (`yuna-init namespace-init <socket> <first process's pidfd>`):
//!   the seat's init in namespace mode. When it dies, the kernel ends every process of the
//!   namespace.
//! - **A guardian per program** (`guardian.rs`), which the init starts.
//!
//! The init serves Yuna's requests, starts a guardian per program, passes each guardian's
//! reports on to Yuna, and reaps every process that ends under it. Each process of the init is in
//! a session of its own, ignores every catchable signal it does not need (`signals.rs`), and ends
//! with its parent ([`Parent`]):
//!
//! - the first process by its parent-death signal, which Yuna sets: SIGKILL in namespace mode;
//!   in tree mode SIGUSR1, on which it SIGKILLs its whole tree first; and when the pipe whose
//!   write end Yuna alone holds hangs up;
//! - pid 1 by its parent-death signal, SIGKILL, and when the first process's pidfd shows it
//!   ended (`getppid` tells a namespace's init nothing). It handles no signal but SIGCHLD, so
//!   that no program of the seat can end it;
//! - each guardian when the init's pidfd shows it ended, which SIGUSR1, its parent-death signal,
//!   wakes it to check: it then SIGKILLs its tree. A SIGUSR1 from a program is checked the same
//!   way, and does nothing.
//!
//! A parent that ended before its child set its signal is found by that check, made after the
//! exec, the race closed either way.
//!
//! In tree mode the init trusts SIGUSR1, which a program of the seat may send it, as it may send
//! SIGKILL: it ends the seat, its tree first.
//!
//! # Its exit status
//!
//! [`Exit`] lists them: a process of the init never panics on what it reads; it exits with a
//! status that names the cause, and says why on standard error, which is Yuna's, when it is a
//! failure: its arguments, a malformed message, or a system call.

#![expect(
    unsafe_code,
    reason = "the descriptors its arguments name, taken as its own, and `unshare`"
)]

use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::process::{Child, ExitCode};
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::{Errno, FdFlags};
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use rustix::process::{
    Pid, PidfdFlags, Signal, WaitOptions, WaitStatus, getpid, pidfd_open, set_child_subreaper,
};
use rustix::thread::UnshareFlags;

use crate::End;
use crate::child::{Setup, hung_up, spawn_part};
use crate::guardian;
use crate::process::has_exited;
use crate::protocol::{
    self, HELLO, Incoming, Message, REPORT_MAX, REQUEST_MAX, SpawnRequest, reason,
};
use crate::seat::Containment;
use crate::signals::{self, PARENT_DEATH_SIGNAL};
use crate::tree::{Finish, TREE_SIGNAL_BOUND, signal_tree, signal_tree_then_continue};

/// The most programs a seat runs at once: guardians whose tree has not ended. Yuna's MCP server
/// runs fewer (`MAX_RUNNING`, 64, in `yuna`'s `mcp/programs/mod.rs`); this bound keeps the init's
/// poll set and its reports bounded whatever its caller.
pub(crate) const MAX_PROGRAMS: usize = 256;

/// The path a process of the init executes `yuna-init` again through: the very file it runs,
/// even when the file it was started from has been replaced or removed since.
const OWN_EXECUTABLE: &str = "/proc/self/exe";

/// Why a process of `yuna-init` ended, as its exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Exit {
    /// Its work is done: a guardian whose tree has ended.
    Done = 0,
    /// Its arguments are not those Yuna gives: it is not run by hand.
    Usage = 2,
    /// The kernel refused the namespaces; Yuna starts the seat again in tree mode.
    Refused = 3,
    /// Its parent ended, or closed its end of the socket.
    ParentGone = 4,
    /// A malformed message, or one where none belongs.
    Protocol = 5,
    /// A system call it cannot do without failed.
    System = 6,
}

/// How a process of the init ends: its exit status, and why, which it writes to standard error.
#[derive(Debug)]
pub(crate) struct Ending {
    status: u8,
    why: String,
}

impl Ending {
    pub(crate) fn new(exit: Exit, why: impl Into<String>) -> Ending {
        Ending {
            status: exit as u8,
            why: why.into(),
        }
    }

    /// Whether the process's work is done, rather than cut short.
    pub(crate) fn is_done(&self) -> bool {
        self.status == Exit::Done as u8
    }

    /// A system call failed.
    pub(crate) fn system(what: &str, error: impl std::fmt::Display) -> Ending {
        Ending::new(Exit::System, format!("{what}: {error}"))
    }
}

/// Runs `yuna-init` with its arguments, in the role they name, and returns its exit status. The
/// whole of the `yuna-init` executable: no other caller.
pub fn run_yuna_init() -> ExitCode {
    // Executed again through /proc/self/exe, it would show as `exe` in `ps` and `top`.
    let _ = rustix::thread::set_name(c"yuna-init");
    let ending = run_role().unwrap_or_else(|ending| ending);
    // A seat ends with its parent, and Yuna logs a refusal itself: only a failure is written, to
    // standard error, which is Yuna's.
    let failures = [Exit::Usage, Exit::Protocol, Exit::System].map(|exit| exit as u8);
    if failures.contains(&ending.status) {
        eprintln!("yuna-init: {}", ending.why);
    }
    ExitCode::from(ending.status)
}

/// The role its arguments name, run.
fn run_role() -> Result<Ending, Ending> {
    let usage = || {
        Ending::new(
            Exit::Usage,
            "Yuna starts yuna-init, with arguments of its own: it is not run by hand",
        )
    };
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .take(8)
        .map(|argument| argument.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| usage())?;
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments.as_slice() {
        ["seat", socket, life, mode] => {
            let wanted = match *mode {
                "namespace" => Containment::Namespace,
                "tree" => Containment::Tree,
                _ => return Err(usage()),
            };
            let [socket, life] = take_descriptors([socket, life])?;
            run_first_process(socket, life, wanted)
        }
        ["namespace-init", socket, first] => {
            let [socket, first] = take_descriptors([socket, first])?;
            run_namespace_init(socket, first)
        }
        ["guardian", socket, init] => {
            let [socket, init] = take_descriptors([socket, init])?;
            guardian::run(socket, init)
        }
        _ => Err(usage()),
    }
}

/// The descriptors whose numbers `arguments` give, which the parent gave this process to own:
/// each checked open, above 2 and named once, then marked close-on-exec, so that a child gets one
/// only when it is given it.
fn take_descriptors<const N: usize>(arguments: [&str; N]) -> Result<[OwnedFd; N], Ending> {
    let mut numbers: [RawFd; N] = [-1; N];
    for (index, argument) in arguments.iter().enumerate() {
        let wrong = |why: &str| Ending::new(Exit::Usage, format!("descriptor {argument:?} {why}"));
        let number: RawFd = argument.parse().map_err(|_| wrong("is not a number"))?;
        if number <= 2 {
            return Err(wrong("is a standard stream"));
        }
        if numbers.contains(&number) {
            return Err(wrong("is named twice"));
        }
        if fs::symlink_metadata(format!("/proc/self/fd/{number}")).is_err() {
            return Err(wrong("is not open"));
        }
        numbers[index] = number;
    }
    Ok(numbers.map(|number| {
        // SAFETY: `number` is open, as `/proc/self/fd` shows, above the standard streams, and
        // named once among the arguments, which are read once, at the process's start, before it
        // opens anything of its own: no value of this process owns it, and its parent gave it for
        // this process to own. The `OwnedFd` is its one owner, and closes it.
        let fd = unsafe { OwnedFd::from_raw_fd(number) };
        // Open, so `fcntl` does not fail; if it did, the descriptor would only stay inheritable.
        let _ = rustix::io::fcntl_setfd(&fd, FdFlags::CLOEXEC);
        fd
    }))
}

/// A pidfd of this very process, which its children check its life by, and which Yuna gets.
fn own_pidfd() -> Result<OwnedFd, Ending> {
    pidfd_open(getpid(), PidfdFlags::empty())
        .map_err(|error| Ending::system("its own pidfd", error))
}

/// What a process of the init checks its parent's end by.
#[derive(Debug)]
pub(crate) enum Parent {
    /// Yuna: the pipe whose write end Yuna alone holds, which hangs up once Yuna's process has
    /// ended; and, for the tree-mode init, the parent-death signal, which also follows the end of
    /// Yuna's thread, trusted.
    Yuna(OwnedFd),
    /// A process of the init's: its pidfd, readable once it has exited. Its parent-death signal
    /// only wakes the child to check it: anyone of the user's may send that signal.
    Process(OwnedFd),
}

impl Parent {
    /// The descriptor to watch: readable, or hung up, once the parent has ended.
    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Parent::Yuna(fd) | Parent::Process(fd) => fd.as_fd(),
        }
    }

    /// Whether the parent has ended, read without waiting.
    pub(crate) fn has_ended(&self) -> bool {
        match self {
            Parent::Yuna(life) => signals::parent_signalled() || hung_up(life),
            Parent::Process(pidfd) => has_exited(pidfd.as_fd()).unwrap_or(true),
        }
    }
}

/// Sends `message` up, to Yuna from the init, or to the init from a guardian, waiting while the
/// socket is full: the reader drains it as it serves. A send that a signal interrupts gives up
/// once `parent` has ended.
pub(crate) fn send_up(
    socket: BorrowedFd<'_>,
    message: &Message,
    descriptors: &[BorrowedFd<'_>],
    parent: &Parent,
) -> Result<(), Ending> {
    let bytes = protocol::encode(message)
        .map_err(|error| Ending::new(Exit::Protocol, format!("a report: {error}")))?;
    send_bytes_up(socket, &bytes, descriptors, parent)
}

/// Sends `bytes` up, as [`send_up`] does.
fn send_bytes_up(
    socket: BorrowedFd<'_>,
    bytes: &[u8],
    descriptors: &[BorrowedFd<'_>],
    parent: &Parent,
) -> Result<(), Ending> {
    loop {
        match protocol::send_bytes(socket, bytes, descriptors, true) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted && !parent.has_ended() => {}
            Err(error) => {
                return Err(Ending::new(
                    Exit::ParentGone,
                    format!("a report cannot be sent up: {error}"),
                ));
            }
        }
    }
}

/// The seat's first process: its hello, then the seat's init in tree mode, or the namespaces and
/// their pid 1 in namespace mode.
fn run_first_process(
    socket: OwnedFd,
    life: OwnedFd,
    wanted: Containment,
) -> Result<Ending, Ending> {
    // Its parent-death signal is SIGKILL in namespace mode: it handles none.
    let wake = signals::install_wake_handlers(wanted == Containment::Tree)
        .map_err(|error| Ending::system("its signals' handlers", error))?;
    let yuna = Parent::Yuna(life);
    // Yuna may have ended before this process set its parent-death signal: then the pipe whose
    // write end Yuna alone held has hung up, and the signal never comes.
    if yuna.has_ended() {
        return Err(Ending::new(
            Exit::ParentGone,
            "Yuna ended before its seat's init started",
        ));
    }
    let me = own_pidfd()?;
    send_bytes_up(socket.as_fd(), HELLO.as_bytes(), &[me.as_fd()], &yuna)?;
    match wanted {
        Containment::Tree => {
            set_child_subreaper(Some(getpid()))
                .map_err(|error| Ending::system("becoming a subreaper", error))?;
            send_up(
                socket.as_fd(),
                &Message::Ready {
                    containment: Containment::Tree,
                },
                &[],
                &yuna,
            )?;
            Init::new(Containment::Tree, socket, me, wake, yuna).run()
        }
        Containment::Namespace => {
            let started = enter_namespaces().and_then(|()| {
                spawn_part(
                    Path::new(OWN_EXECUTABLE),
                    "namespace-init",
                    &[socket.as_fd(), me.as_fd()],
                    &[],
                    Signal::KILL,
                    Setup::MountProc,
                )
                .map_err(|error| refusal(format!("its pid 1 cannot start: {error}"), &error))
            });
            match started {
                Ok(pid_one) => {
                    // The socket is pid 1's now: Yuna reads its end once pid 1 has ended.
                    drop(socket);
                    watch_pid_one(pid_one, &yuna, &wake)
                }
                Err((why, lasting)) => {
                    send_up(
                        socket.as_fd(),
                        &Message::Refused {
                            reason: reason(why.clone()),
                            lasting,
                        },
                        &[],
                        &yuna,
                    )?;
                    Ok(Ending::new(Exit::Refused, why))
                }
            }
        }
    }
}

/// Makes new user, PID and mount namespaces for this process, its uid and gid mapped to
/// themselves, as an unprivileged process may: `setgroups` denied first, which the gid's map
/// needs. The PID namespace holds this process's children, not itself. Returns why the kernel
/// refused, at the step it did.
/// A refusal of the namespaces, with whether it would last: the kernel's policy (EPERM,
/// EACCES, EINVAL, ENOSYS), which every later seat would meet, against a limit or a resource
/// short for a moment (ENOSPC, EUSERS, EAGAIN, ENOMEM), which the next seat may not.
fn refusal(why: String, error: &io::Error) -> (String, bool) {
    let lasting = matches!(
        error.raw_os_error().map(Errno::from_raw_os_error),
        Some(Errno::PERM | Errno::ACCESS | Errno::INVAL | Errno::NOSYS)
    );
    (why, lasting)
}

fn enter_namespaces() -> Result<(), (String, bool)> {
    let uid = rustix::process::geteuid().as_raw();
    let gid = rustix::process::getegid().as_raw();
    let namespaces = UnshareFlags::NEWUSER | UnshareFlags::NEWPID | UnshareFlags::NEWNS;
    // SAFETY: `unshare` is `unsafe` for `CLONE_FILES` alone, which could leave another thread
    // with descriptors of a table it no longer shares; it is not among these flags, and this
    // process has one thread.
    unsafe { rustix::thread::unshare_unsafe(namespaces) }.map_err(|error| {
        let error = io::Error::from(error);
        refusal(
            format!("unshare of user, PID and mount namespaces: {error}"),
            &error,
        )
    })?;
    let write = |file: &str, content: String| {
        fs::write(file, content)
            .map_err(|error| refusal(format!("writing {file}: {error}"), &error))
    };
    write("/proc/self/setgroups", "deny".to_owned())?;
    write("/proc/self/uid_map", format!("{uid} {uid} 1\n"))?;
    write("/proc/self/gid_map", format!("{gid} {gid} 1\n"))?;
    Ok(())
}

/// The first process in namespace mode, once pid 1 runs: it waits for pid 1's end, which it
/// takes as its own exit status, or for Yuna's, on which it ends, pid 1 with it by its
/// parent-death signal.
fn watch_pid_one(mut pid_one: Child, yuna: &Parent, wake: &OwnedFd) -> Result<Ending, Ending> {
    loop {
        let mut fds = [
            PollFd::from_borrowed_fd(yuna.fd(), PollFlags::IN),
            PollFd::new(wake, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(Ending::system("its poll", error)),
        }
        if !fds[0].revents().is_empty() {
            return Ok(Ending::new(
                Exit::ParentGone,
                "Yuna has ended: the seat's namespace ends with its pid 1",
            ));
        }
        signals::drain(wake.as_fd());
        if let Ok(Some(status)) = pid_one.try_wait() {
            let status = status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(Exit::ParentGone as u8);
            return Ok(Ending {
                status,
                why: "the seat's pid 1 has ended".to_owned(),
            });
        }
    }
}

/// The namespace's pid 1: it checks that the first process still lives, says it is ready, with
/// a pidfd of itself, then serves as the seat's init.
fn run_namespace_init(socket: OwnedFd, first: OwnedFd) -> Result<Ending, Ending> {
    // SIGCHLD alone: a namespace's init gets no signal from inside it that it does not handle,
    // so no program of the seat can end it. Its parent-death signal is SIGKILL.
    let wake = signals::install_wake_handlers(false)
        .map_err(|error| Ending::system("its signals' handlers", error))?;
    let first = Parent::Process(first);
    if first.has_ended() {
        return Err(Ending::new(
            Exit::ParentGone,
            "the seat's first process ended before its pid 1 started",
        ));
    }
    let me = own_pidfd()?;
    send_up(
        socket.as_fd(),
        &Message::Ready {
            containment: Containment::Namespace,
        },
        &[me.as_fd()],
        &first,
    )?;
    Init::new(Containment::Namespace, socket, me, wake, first).run()
}

/// A program's guardian, as its init knows it.
struct Guardian {
    program: u64,
    /// Its pid, as the init sees it: the init's child, unreaped until this entry goes.
    pid: i32,
    socket: OwnedFd,
    /// Its end of the socket is closed: nothing more comes from it.
    closed: bool,
    /// The spawn it has not answered yet.
    spawn_request: Option<u64>,
    started: bool,
    program_ended: bool,
    tree_ended: bool,
}

/// The seat's init, in either mode: it serves Yuna's requests and passes its guardians' reports
/// on, until its parent ends.
struct Init {
    containment: Containment,
    yuna: OwnedFd,
    /// A pidfd of itself, which each guardian is given to check the init's life by.
    me: OwnedFd,
    wake: OwnedFd,
    /// Yuna in tree mode, the first process in namespace mode.
    parent: Parent,
    guardians: Vec<Guardian>,
    buffer: Vec<u8>,
}

impl Init {
    fn new(
        containment: Containment,
        yuna: OwnedFd,
        me: OwnedFd,
        wake: OwnedFd,
        parent: Parent,
    ) -> Init {
        Init {
            containment,
            yuna,
            me,
            wake,
            parent,
            guardians: Vec::new(),
            buffer: vec![0; REQUEST_MAX],
        }
    }

    /// Serves until the init ends; in tree mode, its whole tree is SIGKILLed first, whatever
    /// ended it. In namespace mode, the kernel ends the namespace with pid 1.
    fn run(mut self) -> Result<Ending, Ending> {
        let ending = loop {
            if let Err(ending) = self.serve_once() {
                break ending;
            }
        };
        if self.containment == Containment::Tree {
            signal_tree(
                getpid().as_raw_nonzero().get(),
                Signal::KILL,
                Instant::now() + TREE_SIGNAL_BOUND,
                Finish::Confirmed,
            );
        }
        Ok(ending)
    }

    /// Waits for something to do, and does it; its error is what ends the init.
    fn serve_once(&mut self) -> Result<(), Ending> {
        let ready = self.wait()?;
        if ready.parent || self.parent.has_ended() {
            return Err(Ending::new(Exit::ParentGone, "its parent has ended"));
        }
        for program in ready.guardians {
            self.relay(program)?;
        }
        if ready.wake {
            signals::drain(self.wake.as_fd());
            if signals::take_child_ended() {
                self.reap()?;
            }
        }
        if ready.yuna {
            self.serve_requests()?;
        }
        Ok(())
    }

    /// Waits for something to do: nothing runs while nothing comes.
    fn wait(&self) -> Result<Ready, Ending> {
        let open: Vec<&Guardian> = self.guardians.iter().filter(|g| !g.closed).collect();
        let mut fds = Vec::with_capacity(3 + open.len());
        fds.push(PollFd::new(&self.yuna, PollFlags::IN));
        fds.push(PollFd::new(&self.wake, PollFlags::IN));
        fds.push(PollFd::from_borrowed_fd(self.parent.fd(), PollFlags::IN));
        fds.extend(open.iter().map(|g| PollFd::new(&g.socket, PollFlags::IN)));
        match poll(&mut fds, None) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(Ending::system("its poll", error)),
        }
        let ready = |index: usize| !fds[index].revents().is_empty();
        Ok(Ready {
            yuna: ready(0),
            wake: ready(1),
            parent: ready(2),
            guardians: open
                .iter()
                .enumerate()
                .filter(|&(index, _)| ready(3 + index))
                .map(|(_, g)| g.program)
                .collect(),
        })
    }

    /// Serves every request waiting from Yuna.
    fn serve_requests(&mut self) -> Result<(), Ending> {
        loop {
            match protocol::receive(self.yuna.as_fd(), &mut self.buffer, REQUEST_MAX) {
                Ok(Incoming::Message(message, descriptors)) => {
                    self.serve_one(message, descriptors)?
                }
                Ok(Incoming::Nothing) => return Ok(()),
                Ok(Incoming::Closed) => {
                    return Err(Ending::new(Exit::ParentGone, "Yuna closed its socket"));
                }
                Err(error) => {
                    return Err(Ending::new(Exit::Protocol, format!("from Yuna: {error}")));
                }
            }
        }
    }

    fn serve_one(&mut self, message: Message, descriptors: Vec<OwnedFd>) -> Result<(), Ending> {
        match message {
            Message::Spawn(spawn) => self.spawn(spawn, &descriptors),
            Message::SignalProgram {
                request, program, ..
            } => self.forward(program, &message, Some(request)),
            // Nothing waits for an answer: a guardian that cannot take it, its tree ended, is
            // passed over.
            Message::SignalProgramUnanswered { program, .. }
            | Message::Acknowledged { program } => self.forward(program, &message, None),
            Message::SignalSeat { request, signal } => {
                let answer = match self.signal_seat(signal) {
                    Ok(missed) => Message::Signalled { request, missed },
                    Err(why) => Message::Failed {
                        request,
                        reason: reason(why),
                    },
                };
                self.send_to_yuna(&answer, &[])
            }
            _ => Err(Ending::new(
                Exit::Protocol,
                format!("Yuna sent a report: {message:?}"),
            )),
        }
    }

    /// Starts a guardian for the program `spawn` asks for, and passes the request on to it; its
    /// answer comes back through it.
    fn spawn(&mut self, spawn: SpawnRequest, descriptors: &[OwnedFd]) -> Result<(), Ending> {
        let request = spawn.request;
        let program = spawn.program;
        let failed = |why: String| Message::Failed {
            request,
            reason: reason(why),
        };
        if self.guardians.len() >= MAX_PROGRAMS {
            return self.send_to_yuna(
                &failed(format!("this seat runs {MAX_PROGRAMS} programs, its bound")),
                &[],
            );
        }
        if self.guardians.iter().any(|g| g.program == program) {
            return self.send_to_yuna(&failed(format!("program {program} runs already")), &[]);
        }
        let started = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )
        .map_err(io::Error::from)
        .and_then(|(ours, theirs)| {
            let child = spawn_part(
                Path::new(OWN_EXECUTABLE),
                "guardian",
                &[theirs.as_fd(), self.me.as_fd()],
                &[],
                PARENT_DEATH_SIGNAL,
                Setup::Guardian,
            )?;
            Ok((ours, child))
        });
        let (socket, child) = match started {
            Ok(started) => started,
            Err(error) => {
                return self
                    .send_to_yuna(&failed(format!("its guardian cannot start: {error}")), &[]);
            }
        };
        let pid = child.id().cast_signed();
        let given: Vec<BorrowedFd<'_>> = descriptors.iter().map(AsFd::as_fd).collect();
        if let Err(error) = protocol::send(socket.as_fd(), &Message::Spawn(spawn), &given, false) {
            // Its own child, unreaped, so the pid is still its.
            if let Some(pid) = Pid::from_raw(pid) {
                let _ = rustix::process::kill_process(pid, Signal::KILL);
            }
            return self.send_to_yuna(
                &failed(format!("its guardian cannot take the program: {error}")),
                &[],
            );
        }
        self.guardians.push(Guardian {
            program,
            pid,
            socket,
            closed: false,
            spawn_request: Some(request),
            started: false,
            program_ended: false,
            tree_ended: false,
        });
        Ok(())
    }

    /// Passes `message` on to program `program`'s guardian, without waiting; a request it cannot
    /// take fails.
    fn forward(
        &mut self,
        program: u64,
        message: &Message,
        request: Option<u64>,
    ) -> Result<(), Ending> {
        let guardian = self
            .guardians
            .iter()
            .find(|g| g.program == program && !g.closed && !g.tree_ended);
        let why = match guardian {
            Some(guardian) => match protocol::send(guardian.socket.as_fd(), message, &[], false) {
                Ok(()) => return Ok(()),
                Err(error) => format!("program {program}'s guardian takes no request: {error}"),
            },
            None => format!("no program {program} runs in this seat"),
        };
        match request {
            Some(request) => self.send_to_yuna(
                &Message::Failed {
                    request,
                    reason: reason(why),
                },
                &[],
            ),
            // An acknowledgement, or an unanswered signal, for a guardian gone or full: nothing
            // waits for it.
            None => Ok(()),
        }
    }

    /// Signals every process of the seat but the init with an ending signal: SIGTERM, then
    /// SIGCONT, or SIGKILL. Any other is refused: a seat-wide SIGSTOP would stop the guardians,
    /// and a program is frozen alone. Returns how many processes were missed.
    fn signal_seat(&self, signal: Signal) -> Result<u32, String> {
        if signal != Signal::TERM && signal != Signal::KILL {
            return Err(format!(
                "a seat is signalled SIGTERM or SIGKILL alone, not {signal:?}"
            ));
        }
        match self.containment {
            Containment::Namespace => {
                // `kill(-1)` reaches every process the sender may signal, the whole machine's
                // outside a PID namespace: sent only as a namespace's pid 1.
                if getpid() != Pid::INIT {
                    return Err("the seat's init is not its namespace's pid 1".to_owned());
                }
                for signal in [
                    Some(signal),
                    (signal == Signal::TERM).then_some(Signal::CONT),
                ]
                .into_iter()
                .flatten()
                {
                    match rustix::process::kill_process_group(Pid::INIT, signal) {
                        Ok(()) | Err(Errno::SRCH) => {}
                        Err(error) => return Err(format!("kill(-1, {signal:?}): {error}")),
                    }
                }
                Ok(0)
            }
            Containment::Tree => Ok(signal_tree_then_continue(
                getpid().as_raw_nonzero().get(),
                signal,
                Finish::Confirmed,
            )),
        }
    }

    /// Passes on every report waiting from program `program`'s guardian.
    fn relay(&mut self, program: u64) -> Result<(), Ending> {
        loop {
            let Some(index) = self.guardians.iter().position(|g| g.program == program) else {
                return Ok(());
            };
            if self.guardians[index].closed {
                return Ok(());
            }
            let socket = self.guardians[index].socket.as_fd();
            match protocol::receive(socket, &mut self.buffer, REPORT_MAX) {
                Ok(Incoming::Message(message, descriptors)) => {
                    self.pass_on(index, message, &descriptors)?;
                }
                Ok(Incoming::Nothing) => return Ok(()),
                Ok(Incoming::Closed) => {
                    self.guardians[index].closed = true;
                    return Ok(());
                }
                Err(error) => {
                    return Err(Ending::new(
                        Exit::Protocol,
                        format!("from program {program}'s guardian: {error}"),
                    ));
                }
            }
        }
    }

    /// Records a guardian's report, then sends it to Yuna, its descriptors beside it.
    fn pass_on(
        &mut self,
        index: usize,
        message: Message,
        descriptors: &[OwnedFd],
    ) -> Result<(), Ending> {
        let guardian = &mut self.guardians[index];
        let in_place = match &message {
            Message::Started { request, program } => {
                let expected =
                    guardian.spawn_request == Some(*request) && *program == guardian.program;
                if expected {
                    guardian.spawn_request = None;
                    guardian.started = true;
                }
                expected
            }
            Message::Failed { request, .. } => {
                if guardian.spawn_request == Some(*request) {
                    guardian.spawn_request = None;
                }
                true
            }
            Message::Signalled { .. } => true,
            Message::ProgramEnded { program, .. } if *program == guardian.program => {
                guardian.program_ended = true;
                true
            }
            Message::TreeEnded { program } if *program == guardian.program => {
                guardian.tree_ended = true;
                true
            }
            _ => false,
        };
        if !in_place {
            return Err(Ending::new(
                Exit::Protocol,
                format!(
                    "program {}'s guardian sent a message out of place: {message:?}",
                    guardian.program
                ),
            ));
        }
        let given: Vec<BorrowedFd<'_>> = descriptors.iter().map(AsFd::as_fd).collect();
        self.send_to_yuna(&message, &given)
    }

    /// Reaps every child that has ended: guardians, whose last reports it passes on, and in
    /// namespace mode, or as a subreaper in tree mode, every orphan given to the init.
    fn reap(&mut self) -> Result<(), Ending> {
        loop {
            match rustix::process::wait(WaitOptions::NOHANG) {
                Ok(Some((pid, status))) => {
                    let pid = pid.as_raw_nonzero().get();
                    if let Some(guardian) = self.guardians.iter().find(|g| g.pid == pid) {
                        let program = guardian.program;
                        self.relay(program)?;
                        self.guardian_ended(program, status)?;
                    }
                }
                Ok(None) => return Ok(()),
                Err(Errno::INTR) => {}
                // ECHILD: no child left.
                Err(_) => return Ok(()),
            }
        }
    }

    /// Forgets program `program`'s guardian, reaped with `status`, and says to Yuna what it could
    /// not: killed by `kill -9 -1` in its own seat, it reported nothing.
    fn guardian_ended(&mut self, program: u64, status: WaitStatus) -> Result<(), Ending> {
        let Some(index) = self.guardians.iter().position(|g| g.program == program) else {
            return Ok(());
        };
        let guardian = self.guardians.remove(index);
        if let Some(request) = guardian.spawn_request {
            let end = End::of(status).unwrap_or(End::Unknown);
            return self.send_to_yuna(
                &Message::Failed {
                    request,
                    reason: format!(
                        "its guardian ended, {end:?}, before it said the program started: the \
                         program may have run"
                    ),
                },
                &[],
            );
        }
        if guardian.started && !guardian.program_ended {
            self.send_to_yuna(
                &Message::ProgramEnded {
                    program,
                    end: End::Unknown,
                },
                &[],
            )?;
        }
        if guardian.started && !guardian.tree_ended {
            self.send_to_yuna(&Message::TreeEnded { program }, &[])?;
        }
        Ok(())
    }

    fn send_to_yuna(
        &self,
        message: &Message,
        descriptors: &[BorrowedFd<'_>],
    ) -> Result<(), Ending> {
        send_up(self.yuna.as_fd(), message, descriptors, &self.parent)
    }
}

/// What a wait of the init's found ready.
struct Ready {
    yuna: bool,
    wake: bool,
    parent: bool,
    /// The programs whose guardian has written.
    guardians: Vec<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's policy refuses the namespaces for good; a limit or a resource short for a
    /// moment does not, so that the next seat tries them again.
    #[test]
    fn a_policy_refusal_lasts_and_a_limit_reached_does_not() {
        let lasts = |errno: Errno| refusal(String::new(), &io::Error::from(errno)).1;
        for policy in [Errno::PERM, Errno::ACCESS, Errno::INVAL, Errno::NOSYS] {
            assert!(lasts(policy), "{policy:?}");
        }
        for moment in [Errno::NOSPC, Errno::USERS, Errno::AGAIN, Errno::NOMEM] {
            assert!(!lasts(moment), "{moment:?}");
        }
        assert!(!refusal(String::new(), &io::Error::other("no errno")).1);
    }
}
