//! How each process of a seat's init starts: `yuna-init` executed in a role, in a session of its
//! own, with a parent-death signal, the descriptors it is given and no other, standard input and
//! output on `/dev/null`, its standard error its parent's, and an empty environment. Yuna starts
//! the seat's first process through it (`seat.rs`), and `yuna-init` its pid 1 and each guardian
//! (`init.rs`).
//!
//! What runs between the fork and the exec is a fixed list of system calls, [`Setup`], which
//! allocate nothing: Yuna's process has threads, so its child may only make async-signal-safe
//! calls.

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
use rustix::process::{Signal, set_parent_process_death_signal, setsid};

use crate::process::{give_descriptors, keep_descriptors_from_the_program};
use crate::signals::{Disposition, set_all_dispositions_but};

/// What the child does, after its session and its parent-death signal, before it executes
/// `yuna-init`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setup {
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

/// Starts `program`, `yuna-init`, as `yuna-init <role> <descriptors…> <words…>`: the numbers of
/// the descriptors `given`, which it inherits, and no other of this process's above 2. In a
/// session of its own, with `death_signal` as its parent-death signal, its limit of open files
/// the one Yuna started with, and `setup` done before it executes.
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
    keep_descriptors_from_the_program(&mut command);
    // SAFETY: each number is of a descriptor that `given` borrows, or that `copies` owns, both
    // open until this function returns, after the command's one spawn, and keeping their numbers
    // until then.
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
    let child = command.spawn();
    drop(copies);
    child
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
