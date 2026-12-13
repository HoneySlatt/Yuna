//! A program's guardian, `yuna-init guardian <socket> <init's pidfd>`: one per program, started
//! by the seat's init ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
//!
//! It is a subreaper, in a session of its own: it starts its program in a process group of its
//! own, and every orphan under it stays with it, so that the program's processes are exactly its
//! tree, a double fork with `setsid` included. It reports to the init, which passes it on to
//! Yuna: the program started, with a pidfd of itself and one of the program, from which Yuna
//! reads their pids as it sees them; the program's own end; and its tree's end, when no process
//! is left under it, on which it exits. It signals its tree on request, through pidfds checked
//! against it (`tree.rs`), and answers how many processes it missed, unless the request asks for
//! no answer.
//!
//! It reaps nothing until Yuna has read the started program's pids, or [`ACKNOWLEDGEMENT_BOUND`]
//! has passed: a pidfd names a process reaped already, but `/proc` no longer gives its pid.
//!
//! When the init's pidfd shows that it has ended, it SIGKILLs its tree, then exits. SIGUSR1, its
//! parent-death signal, wakes it to check: a SIGUSR1 a program sends does nothing. It ignores
//! every other catchable signal but SIGCHLD, from before its exec on (`child.rs`), so that a
//! program's `kill -1` never ends it; its program gets every one back at its default.

#![expect(
    unsafe_code,
    reason = "the closure between fork and exec that gives the program back the signals the init ignores"
)]

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{PidfdFlags, Signal, WaitOptions, getpid, pidfd_open, set_child_subreaper};

use crate::End;
use crate::init::{Ending, Exit, Parent, send_up};
use crate::process::keep_descriptors_from_the_program;
use crate::protocol::{self, Incoming, Message, REQUEST_MAX, SpawnRequest, reason};
use crate::signals::{self, Disposition, set_all_dispositions_but};
use crate::tree::{Finish, TREE_SIGNAL_BOUND, signal_tree, signal_tree_then_continue};

/// How long a guardian waits for its spawn request, which its init sends as soon as it started
/// it.
const SPAWN_REQUEST_BOUND: Duration = Duration::from_secs(5);

/// How long a guardian waits for Yuna to have read its program's pid before it reaps anything:
/// Yuna's own wait for the started program's answer.
const ACKNOWLEDGEMENT_BOUND: Duration = Duration::from_secs(5);

/// Runs a guardian, given its socket to the init and the init's pidfd.
pub(crate) fn run(socket: OwnedFd, init: OwnedFd) -> Result<Ending, Ending> {
    let wake = signals::install_wake_handlers(true)
        .map_err(|error| Ending::system("its signals' handlers", error))?;
    set_child_subreaper(Some(getpid()))
        .map_err(|error| Ending::system("becoming a subreaper", error))?;
    let init = Parent::Process(init);
    // The init may have ended before this process set its parent-death signal, or before it set
    // its handler, the signal ignored until then.
    if init.has_ended() {
        return Err(Ending::new(
            Exit::ParentGone,
            "the init ended before this guardian started",
        ));
    }
    let mut buffer = vec![0; REQUEST_MAX];
    let (spawn, descriptors) = wait_for_spawn(&socket, &wake, &init, &mut buffer)?;
    let request = spawn.request;
    let program = spawn.program;
    let name = spawn.argv.first().cloned().unwrap_or_default();
    let child = match start_program(spawn, descriptors) {
        Ok(child) => child,
        Err(error) => {
            send_up(
                socket.as_fd(),
                &Message::Failed {
                    request,
                    reason: reason(format!("{name:?} cannot start: {error}")),
                },
                &[],
                &init,
            )?;
            return Ok(Ending::new(Exit::Done, "its program could not start"));
        }
    };
    let mut guardian = Guardian {
        socket,
        wake,
        init,
        program,
        pid: child.id().cast_signed(),
        buffer,
        reaping_from: Some(Instant::now() + ACKNOWLEDGEMENT_BOUND),
    };
    // Reaped through `wait`, with every orphan, never through `Child`.
    drop(child);
    let ending = guardian
        .report_started(request)
        .map_or_else(|ending| ending, |()| guardian.serve());
    if !ending.is_done() {
        // Whatever ended it before its tree did, its tree ends with it.
        signal_tree(
            getpid().as_raw_nonzero().get(),
            Signal::KILL,
            Instant::now() + TREE_SIGNAL_BOUND,
            Finish::Confirmed,
        );
    }
    Ok(ending)
}

/// Waits, at most [`SPAWN_REQUEST_BOUND`], for the guardian's one spawn request.
fn wait_for_spawn(
    socket: &OwnedFd,
    wake: &OwnedFd,
    init: &Parent,
    buffer: &mut [u8],
) -> Result<(SpawnRequest, Vec<OwnedFd>), Ending> {
    let deadline = Instant::now() + SPAWN_REQUEST_BOUND;
    loop {
        match protocol::receive(socket.as_fd(), buffer, REQUEST_MAX) {
            Ok(Incoming::Message(Message::Spawn(spawn), descriptors)) => {
                return Ok((spawn, descriptors));
            }
            Ok(Incoming::Message(message, _)) => {
                return Err(Ending::new(
                    Exit::Protocol,
                    format!("a message before its spawn: {message:?}"),
                ));
            }
            Ok(Incoming::Nothing) => {}
            Ok(Incoming::Closed) => {
                return Err(Ending::new(Exit::ParentGone, "the init closed its socket"));
            }
            Err(error) => {
                return Err(Ending::new(
                    Exit::Protocol,
                    format!("from the init: {error}"),
                ));
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Ending::new(
                Exit::Protocol,
                format!(
                    "no spawn request came within {} s",
                    SPAWN_REQUEST_BOUND.as_secs()
                ),
            ));
        }
        let mut fds = [
            PollFd::new(socket, PollFlags::IN),
            PollFd::new(wake, PollFlags::IN),
            PollFd::from_borrowed_fd(init.fd(), PollFlags::IN),
        ];
        let timeout = Timespec::try_from(left).ok();
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(Ending::system("its poll", error)),
        }
        if !fds[2].revents().is_empty() || init.has_ended() {
            return Err(Ending::new(Exit::ParentGone, "the init has ended"));
        }
        signals::drain(wake.as_fd());
    }
}

/// Starts the program `spawn` asks for: its arguments, exactly its environment, its folder,
/// standard input on `/dev/null`, its output and errors to `descriptors`, in a process group of
/// its own, with the signals the init ignores back to their defaults, and none of the guardian's
/// descriptors.
fn start_program(spawn: SpawnRequest, descriptors: Vec<OwnedFd>) -> std::io::Result<Child> {
    let [output, errors]: [OwnedFd; 2] = descriptors
        .try_into()
        .map_err(|_| std::io::Error::other("a spawn without its two descriptors"))?;
    let Some((program, arguments)) = spawn.argv.split_first() else {
        return Err(std::io::Error::other("a spawn without a program"));
    };
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env_clear()
        .envs(spawn.environment)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(errors))
        .process_group(0);
    if let Some(cwd) = spawn.cwd {
        command.current_dir(cwd);
    }
    keep_descriptors_from_the_program(&mut command);
    // SAFETY: the closure runs in the child between fork and exec, where only async-signal-safe
    // calls are sound: `sigaction` calls through the C library, one per signal, which allocate
    // nothing, an errno turning into an `io::Error` without a box; and the guardian has a single
    // thread.
    unsafe {
        command.pre_exec(|| set_all_dispositions_but(&[], Disposition::Default));
    }
    command.spawn()
}

/// A guardian whose program runs.
struct Guardian {
    socket: OwnedFd,
    wake: OwnedFd,
    init: Parent,
    program: u64,
    /// The program's own process, the guardian's child: its end is the program's.
    pid: i32,
    buffer: Vec<u8>,
    /// Until Yuna has read the program's pid: when the guardian reaps anyway.
    reaping_from: Option<Instant>,
}

impl Guardian {
    /// Says the program started, with a pidfd of the guardian and one of the program, from
    /// which Yuna reads their pids as it sees them: the program is the guardian's child,
    /// unreaped, so its pid is still its own.
    fn report_started(&self, request: u64) -> Result<(), Ending> {
        let pidfds = rustix::process::Pid::from_raw(self.pid)
            .ok_or(Errno::SRCH)
            .and_then(|pid| pidfd_open(pid, PidfdFlags::empty()))
            .and_then(|program| Ok((pidfd_open(getpid(), PidfdFlags::empty())?, program)))
            .map_err(|error| Ending::system("the pidfds of the program and its guardian", error))?;
        let (me, program) = pidfds;
        send_up(
            self.socket.as_fd(),
            &Message::Started {
                request,
                program: self.program,
            },
            &[me.as_fd(), program.as_fd()],
            &self.init,
        )
    }

    /// Serves until its tree has ended, or something ends it first.
    fn serve(&mut self) -> Ending {
        loop {
            match self.serve_once() {
                Ok(None) => {}
                Ok(Some(ending)) | Err(ending) => return ending,
            }
        }
    }

    /// Waits for something to do, and does it: some ending once the guardian is done.
    fn serve_once(&mut self) -> Result<Option<Ending>, Ending> {
        let timeout = self.reaping_from.map(|from| {
            Timespec::try_from(from.saturating_duration_since(Instant::now())).unwrap_or(Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            })
        });
        let mut fds = [
            PollFd::new(&self.socket, PollFlags::IN),
            PollFd::new(&self.wake, PollFlags::IN),
            PollFd::from_borrowed_fd(self.init.fd(), PollFlags::IN),
        ];
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(Ending::system("its poll", error)),
        }
        let socket_ready = !fds[0].revents().is_empty();
        let wake_ready = !fds[1].revents().is_empty();
        if !fds[2].revents().is_empty() || self.init.has_ended() {
            return Err(Ending::new(Exit::ParentGone, "the init has ended"));
        }
        if wake_ready {
            signals::drain(self.wake.as_fd());
        }
        if socket_ready {
            self.serve_requests()?;
        }
        if self.reaping_from.is_some_and(|from| Instant::now() >= from) {
            self.reaping_from = None;
        }
        if self.reaping_from.is_none() {
            return self.reap();
        }
        Ok(None)
    }

    /// Serves every request waiting from the init.
    fn serve_requests(&mut self) -> Result<(), Ending> {
        loop {
            match protocol::receive(self.socket.as_fd(), &mut self.buffer, REQUEST_MAX) {
                Ok(Incoming::Message(Message::Acknowledged { program }, _))
                    if program == self.program =>
                {
                    self.reaping_from = None;
                }
                Ok(Incoming::Message(
                    Message::SignalProgram {
                        request,
                        program,
                        signal,
                    },
                    _,
                )) if program == self.program => {
                    let missed = signal_tree_then_continue(
                        getpid().as_raw_nonzero().get(),
                        signal,
                        Finish::Confirmed,
                    );
                    send_up(
                        self.socket.as_fd(),
                        &Message::Signalled { request, missed },
                        &[],
                        &self.init,
                    )?;
                }
                Ok(Incoming::Message(Message::SignalProgramUnanswered { program, signal }, _))
                    if program == self.program =>
                {
                    signal_tree_then_continue(
                        getpid().as_raw_nonzero().get(),
                        signal,
                        Finish::Unconfirmed,
                    );
                }
                Ok(Incoming::Message(message, _)) => {
                    return Err(Ending::new(
                        Exit::Protocol,
                        format!("a message out of place: {message:?}"),
                    ));
                }
                Ok(Incoming::Nothing) => return Ok(()),
                Ok(Incoming::Closed) => {
                    return Err(Ending::new(Exit::ParentGone, "the init closed its socket"));
                }
                Err(error) => {
                    return Err(Ending::new(
                        Exit::Protocol,
                        format!("from the init: {error}"),
                    ));
                }
            }
        }
    }

    /// Reaps every process under the guardian that has ended, the program's end reported; once
    /// none is left, reports the tree's end, and is done.
    fn reap(&mut self) -> Result<Option<Ending>, Ending> {
        loop {
            match rustix::process::wait(WaitOptions::NOHANG) {
                Ok(Some((pid, status))) => {
                    if pid.as_raw_nonzero().get() == self.pid {
                        let end = End::of(status).unwrap_or(End::Unknown);
                        send_up(
                            self.socket.as_fd(),
                            &Message::ProgramEnded {
                                program: self.program,
                                end,
                            },
                            &[],
                            &self.init,
                        )?;
                    }
                }
                Ok(None) => return Ok(None),
                Err(Errno::INTR) => {}
                Err(Errno::CHILD) => {
                    send_up(
                        self.socket.as_fd(),
                        &Message::TreeEnded {
                            program: self.program,
                        },
                        &[],
                        &self.init,
                    )?;
                    return Ok(Some(Ending::new(Exit::Done, "its tree has ended")));
                }
                Err(error) => return Err(Ending::system("reaping its tree", error)),
            }
        }
    }
}
