//! How everything Yuna starts leaves it: in a session of its own, with a parent-death signal, the
//! descriptors it is given and no other, the limit of open files Yuna started with, and none of
//! Yuna's ambient capabilities
//! ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
//! Two kinds of processes start through it, by one function, [`spawn_leaving_yuna`]:
//!
//! - **Yuna's own processes** ([`spawn_own_process`]): Xwayland and each seat's dbus-daemon,
//!   programs of others' that run outside every seat, SIGKILL their parent-death signal.
//! - **The processes of a seat's init** ([`spawn_part`]): `yuna-init` executed in a role, standard
//!   input and output on `/dev/null`, its standard error its parent's, and an empty environment.
//!   Yuna starts the seat's first process through it (`seat.rs`), and `yuna-init` its pid 1 and
//!   each guardian (`init.rs`).
//!
//! What runs between the fork and the exec is a fixed list of system calls, [`Setup`], which
//! allocate nothing: Yuna's process has threads, so its child may only make async-signal-safe
//! calls.
//!
//! A parent-death signal follows the *thread* that forked, not the process: Yuna starts every
//! process from its state thread, which lives as long as it.

#![expect(
    unsafe_code,
    reason = "the closure between fork and exec, and the descriptors given to the child"
)]

use std::ffi::CStr;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use rustix::io::Errno;
use rustix::mount::{MountFlags, MountPropagationFlags, mount, mount_change};
use rustix::process::{
    Pid, PidfdFlags, Signal, WaitOptions, getpid, getppid, kill_process, pidfd_open,
    set_parent_process_death_signal, setsid, waitpid,
};

use crate::process::{give_descriptors, keep_descriptors_from_the_program};
use crate::signals::{Disposition, set_all_dispositions_but};

/// What the child does, after its session and its parent-death signal, before it executes its
/// program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setup {
    /// One of Yuna's own processes ([`spawn_own_process`]): it keeps none of Yuna's ambient
    /// capabilities, and reads its parent's pid again, which must still be `parent`, Yuna's. A
    /// program of others' cannot check Yuna's life after its exec, as `yuna-init` does through
    /// its pipe: a Yuna that ended before the parent-death signal was set has given the child to
    /// another parent, and the child exits before it runs its program.
    OwnProcess {
        /// Yuna's pid, read before the fork.
        parent: Pid,
    },
    /// The seat's first process, which Yuna starts: it keeps none of Yuna's ambient capabilities
    /// (`CAP_SYS_NICE` for the session's Yuna, ADR-0135), and ignores every signal it can but
    /// SIGCHLD and its parent-death signal, which keeps its default until its handler is set:
    /// a Yuna that ends that early ends it, its tree empty. Every process under it inherits the
    /// signals ignored; the guardians give their programs every one back at its default.
    LeaveYuna,
    /// The namespace's pid 1, in its new PID and mount namespaces: `/` is made a slave mount
    /// recursively, so that no mount of the seat's reaches Yuna's, and a `/proc` of the
    /// namespace's own is mounted, so that a program's pid matches its `/proc`. It runs before the
    /// exec, while the process still holds the capabilities its user namespace gave: a process
    /// whose uid is not 0 loses them at its exec.
    MountProc,
    /// A guardian: it ignores every signal it can but SIGCHLD, its parent-death signal included
    /// until it has set its handler; it then checks the init's pidfd, which a death signal lost
    /// meanwhile cannot hide.
    Guardian,
}

impl Setup {
    /// Runs between the fork and the exec, `death_signal` being the child's: system calls alone,
    /// which allocate nothing, an `Errno` turning into an `io::Error` without a box.
    fn run(self, death_signal: Signal) -> io::Result<()> {
        match self {
            Setup::OwnProcess { parent } => {
                rustix::thread::clear_ambient_capability_set()?;
                if getppid() != Some(parent) {
                    return Err(Errno::SRCH.into());
                }
            }
            Setup::LeaveYuna => {
                rustix::thread::clear_ambient_capability_set()?;
                set_all_dispositions_but(&[Signal::CHILD, death_signal], Disposition::Ignored)?;
            }
            Setup::MountProc => {
                const ROOT: &CStr = c"/";
                const PROC: &CStr = c"/proc";
                const PROC_FS: &CStr = c"proc";
                mount_change(
                    ROOT,
                    MountPropagationFlags::DOWNSTREAM | MountPropagationFlags::REC,
                )?;
                mount(
                    PROC_FS,
                    PROC,
                    PROC_FS,
                    MountFlags::NOSUID | MountFlags::NODEV | MountFlags::NOEXEC,
                    None,
                )?;
            }
            Setup::Guardian => {
                set_all_dispositions_but(&[Signal::CHILD], Disposition::Ignored)?;
            }
        }
        Ok(())
    }
}

/// One of Yuna's own processes, just started: its pid, and a pidfd that names it, through which
/// it is watched, signalled and reaped, never through its pid.
#[derive(Debug)]
pub struct OwnProcess {
    /// Its pid, in Yuna's PID namespace.
    pub pid: Pid,
    /// A pidfd that names it: readable once it has ended, and what reaps it.
    pub pidfd: OwnedFd,
}

/// Starts `command`, one of Yuna's own processes, Xwayland or a seat's dbus-daemon, as everything
/// Yuna starts is (ADR-0174): in a session of its own, so that it leads its own process group and a
/// signal to Yuna's group misses it; with SIGKILL as its parent-death signal, so that it ends with
/// Yuna however Yuna ends; inheriting the descriptors `given` and no other of Yuna's above 2; with
/// the limit of open files Yuna started with; and with none of Yuna's ambient capabilities. Its
/// program, arguments, environment, folder and standard streams are `command`'s, which must not
/// ask for a process group of its own: the session would be refused.
///
/// A Yuna that ends before the child has set its parent-death signal is caught by the child: it
/// reads its parent's pid again once the signal is set, and exits before it runs its program when
/// another has adopted it.
///
/// The parent-death signal follows the *thread* that calls this, not the process: Yuna calls it
/// from its state thread, which lives as long as Yuna. Started from a thread that then ends, the
/// process is killed with it.
///
/// A descriptor of `given` numbered 0 to 2 is refused, `InvalidInput`: the number `command`'s
/// arguments give it would be the child's standard stream's. The caller reaps the process through
/// its pidfd, or by a reaping of every child such as `yuna mcp`'s: never through a `Child`.
pub fn spawn_own_process(command: Command, given: &[BorrowedFd<'_>]) -> io::Result<OwnProcess> {
    let parent = getpid();
    let child = spawn_leaving_yuna(command, given, Signal::KILL, Setup::OwnProcess { parent })?;
    let pid = Pid::from_child(&child);
    drop(child);
    match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(pidfd) => Ok(OwnProcess { pid, pidfd }),
        Err(error) => {
            // Without a pidfd it would be neither watched nor ended: it goes at once.
            let _ = kill_process(pid, Signal::KILL);
            let _ = waitpid(Some(pid), WaitOptions::empty());
            Err(error.into())
        }
    }
}

/// Starts `program`, `yuna-init`, as `yuna-init <role> <descriptors…> <words…>`: the numbers of
/// the descriptors `given`, which it inherits, and no other of this process's above 2, with
/// `death_signal` as its parent-death signal and `setup` done before it executes, as
/// [`spawn_leaving_yuna`] starts it.
///
/// The parent-death signal follows the thread that calls this, not the process: the child gets
/// it when that thread ends.
pub(crate) fn spawn_part(
    program: &Path,
    role: &str,
    given: &[BorrowedFd<'_>],
    words: &[&str],
    death_signal: Signal,
    setup: Setup,
) -> io::Result<Child> {
    // A descriptor numbered 0 to 2 would be replaced by the child's standard streams: it is
    // given as a copy above them.
    let mut copies: Vec<OwnedFd> = Vec::new();
    let mut numbers = Vec::with_capacity(given.len());
    for fd in given {
        if fd.as_raw_fd() > 2 {
            numbers.push(fd.as_raw_fd());
        } else {
            let copy = rustix::io::fcntl_dupfd_cloexec(fd, 3)?;
            numbers.push(copy.as_raw_fd());
            copies.push(copy);
        }
    }
    let mut command = Command::new(program);
    command
        .arg0("yuna-init")
        .arg(role)
        .args(numbers.iter().map(i32::to_string))
        .args(words)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let above_streams: Vec<BorrowedFd<'_>> = given
        .iter()
        .filter(|fd| fd.as_raw_fd() > 2)
        .copied()
        .chain(copies.iter().map(AsFd::as_fd))
        .collect();
    spawn_leaving_yuna(command, &above_streams, death_signal, setup)
}

/// Starts `command` as everything Yuna starts leaves it: in a session of its own, with
/// `death_signal` as its parent-death signal, then `setup` done; inheriting the descriptors
/// `given`, each above 2, and no other of this process's above 2; with the limit of open files
/// Yuna started with. The one function between a fork of Yuna's, or of `yuna-init`'s, and its
/// exec. A descriptor of `given` numbered 0 to 2 is refused.
fn spawn_leaving_yuna(
    mut command: Command,
    given: &[BorrowedFd<'_>],
    death_signal: Signal,
    setup: Setup,
) -> io::Result<Child> {
    if let Some(fd) = given.iter().find(|fd| fd.as_raw_fd() <= 2) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "descriptor {} would be the child's standard stream",
                fd.as_raw_fd()
            ),
        ));
    }
    keep_descriptors_from_the_program(&mut command);
    let numbers = given.iter().map(AsRawFd::as_raw_fd).collect();
    // SAFETY: each number is of a descriptor that `given` borrows, open, and keeping its number,
    // until this function returns, after the command's one spawn: `command` is this function's
    // own, dropped here.
    unsafe { give_descriptors(&mut command, numbers) };
    // SAFETY: the closure runs in the child between fork and exec, after those that mark and
    // give the descriptors, where only async-signal-safe calls are sound: `setsid` and `prctl`
    // through rustix, then `setup`'s system calls, which `Setup::run` lists, none allocating: its
    // paths are C strings already, and each `Errno` turns into an `io::Error` without a box. It
    // captures two `Copy` values, copied in before the fork.
    unsafe {
        command.pre_exec(move || {
            setsid()?;
            set_parent_process_death_signal(Some(death_signal))?;
            setup.run(death_signal)
        });
    }
    command.spawn()
}

/// Whether the pipe's other end is closed, read without waiting: its writer has ended.
pub(crate) fn hung_up(pipe: impl AsFd) -> bool {
    let no_wait = rustix::event::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let mut fds = [rustix::event::PollFd::new(
        &pipe,
        rustix::event::PollFlags::IN,
    )];
    loop {
        match rustix::event::poll(&mut fds, Some(&no_wait)) {
            Ok(_) => {
                return fds[0]
                    .revents()
                    .intersects(rustix::event::PollFlags::HUP | rustix::event::PollFlags::ERR);
            }
            Err(Errno::INTR) => {}
            // Unreadable: as good as gone.
            Err(_) => return true,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]
mod tests {
    use std::time::Duration;

    use rustix::pipe::{PipeFlags, pipe_with};

    use super::*;
    use crate::process::{fields_after_name, reap, wait_exited};

    /// How long a test waits, at most, for a killed process to end: generous, for a machine under
    /// load. Not a timed measurement.
    const BOUND: Duration = Duration::from_secs(10);

    /// `sleep 30`, its standard streams on `/dev/null`.
    fn sleeper() -> Command {
        let mut command = Command::new("sleep");
        command
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Ends `own` and reaps it.
    fn end(own: &OwnProcess) {
        let _ = rustix::process::pidfd_send_signal(&own.pidfd, Signal::KILL);
        assert!(wait_exited(own.pidfd.as_fd(), BOUND));
        let _ = reap(own.pidfd.as_fd());
    }

    #[test]
    fn an_own_process_leads_a_session_of_its_own_and_inherits_its_descriptors_alone() {
        let (_given_read, given) = pipe_with(PipeFlags::CLOEXEC).expect("a pipe");
        // Without close-on-exec: inherited by any program that is not set up.
        let (_kept_read, kept) = pipe_with(PipeFlags::empty()).expect("a pipe");
        let own = spawn_own_process(sleeper(), &[given.as_fd()]).expect("sleep starts");
        let pid = own.pid.as_raw_nonzero().get();
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("its stat");
        let fields: Vec<&str> = fields_after_name(&stat).expect("a stat line").collect();
        let open = |fd: &OwnedFd| {
            std::fs::symlink_metadata(format!("/proc/{pid}/fd/{}", fd.as_raw_fd())).is_ok()
        };
        let (holds_given, holds_kept) = (open(&given), open(&kept));
        end(&own);
        // State, parent, group, session.
        assert_eq!(fields[2], pid.to_string(), "its group: {stat}");
        assert_eq!(fields[3], pid.to_string(), "its session: {stat}");
        assert!(holds_given, "the descriptor given is not inherited");
        assert!(!holds_kept, "a descriptor not given is inherited");
    }

    #[test]
    fn a_standard_stream_is_refused_as_a_descriptor_given() {
        let stdin = std::io::stdin();
        let refused = spawn_own_process(sleeper(), &[stdin.as_fd()]).expect_err("refused");
        assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{refused}");
    }

    /// Its parent-death signal follows the thread that started it: Yuna's state thread, which
    /// lives as long as Yuna. A thread that ends ends it.
    #[test]
    fn an_own_process_started_from_a_thread_that_ends_is_killed() {
        let pidfd = std::thread::spawn(|| {
            spawn_own_process(sleeper(), &[])
                .expect("sleep starts")
                .pidfd
        })
        .join()
        .expect("the thread");
        let ended = wait_exited(pidfd.as_fd(), BOUND);
        if !ended {
            let _ = rustix::process::pidfd_send_signal(&pidfd, Signal::KILL);
        }
        let end = reap(pidfd.as_fd());
        assert!(ended, "it outlived the thread that started it");
        assert_eq!(end, Some(crate::End::Killed(Signal::KILL.as_raw())));
    }
}
