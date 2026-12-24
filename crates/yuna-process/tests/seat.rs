//! A seat's programs under `yuna-init`, run for real: each test runs in namespace mode and in tree
//! mode, namespace mode skipped, with its reason printed, where the kernel refuses the namespaces.
//! With `YUNA_REQUIRE_NAMESPACES=1` in the environment, every such skip is a failure instead, and
//! so is a test that needs `unshare --user` where it does not work: CI sets it, after lifting the
//! refusal, so that namespace mode can never pass untested there.
//!
//! The tests that kill the process that started a seat, or that run it in a user namespace of its
//! own, run a "Yuna" of their own: this test binary again, as [`helper`], which a variable of the
//! environment turns into a seat's starter, or into a fake init that answers wrongly. A helper
//! that fails fails its test.
//!
//! Every wait has a bound, generous for a machine under load: none is a timed measurement. In tree
//! mode no test runs `kill -1` in a seat: it would reach every process of the user's.

#![allow(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open};
use yuna_process::{
    Containment, End, Member, ProgramStart, Report, Seat, SeatSignal, Started, find_program,
    has_exited,
};

/// The `yuna-init` cargo built beside these tests.
const INIT: &str = env!("CARGO_BIN_EXE_yuna-init");

/// How long a test waits for what a seat does, at most.
const BOUND: Duration = Duration::from_secs(15);

/// The variable that makes this binary a seat's starter, and which role it plays.
const HELPER_ROLE: &str = "YUNA_PROCESS_TEST_HELPER";

/// How long a helper runs, at most, if nothing ends it.
const HELPER_LIFE: Duration = Duration::from_secs(120);

const BOTH_MODES: [Containment; 2] = [Containment::Namespace, Containment::Tree];

/// The variable that turns every skip of namespace mode into a failure.
const REQUIRE_NAMESPACES: &str = "YUNA_REQUIRE_NAMESPACES";

/// Skips what needs namespaces, `why` printed; fails instead where they are required.
fn skip_namespaces(why: &str) {
    assert!(
        std::env::var_os(REQUIRE_NAMESPACES).is_none_or(|value| value != "1"),
        "{REQUIRE_NAMESPACES}=1, but {why}"
    );
    eprintln!("namespace mode skipped: {why}");
}

/// Starts a seat contained as `wanted`; none, its reason printed, when namespace mode was asked
/// and the kernel refuses it, a failure where the namespaces are required.
fn start(wanted: Containment) -> Option<Seat> {
    let seat = Seat::start_with_init(Path::new(INIT), wanted).expect("the seat starts");
    if seat.containment() != wanted {
        skip_namespaces(&format!(
            "the kernel refuses them: {}",
            seat.refusal().unwrap_or("no reason")
        ));
        return None;
    }
    Some(seat)
}

/// The environment the tests' programs get: the test's search path alone.
fn environment() -> Vec<(OsString, OsString)> {
    vec![(
        "PATH".into(),
        std::env::var_os("PATH").expect("a search path"),
    )]
}

/// An executable on the test's search path, by its absolute path: a program with an empty
/// environment finds none.
fn absolute(name: &str) -> PathBuf {
    find_program(name, &std::env::var_os("PATH").expect("a search path"))
        .unwrap_or_else(|| panic!("{name} on the search path"))
}

/// A program's output, read line by line within a bound.
struct Output {
    read: OwnedFd,
    pending: Vec<u8>,
}

/// A pipe: the program's end, and the test's [`Output`].
fn output() -> (OwnedFd, Output) {
    let (read, write) = pipe_with(PipeFlags::CLOEXEC).expect("a pipe");
    (
        write,
        Output {
            read,
            pending: Vec::new(),
        },
    )
}

impl Output {
    /// The next line, waiting at most [`BOUND`]; none at the end of the output.
    fn line(&mut self) -> Option<String> {
        let deadline = Instant::now() + BOUND;
        loop {
            if let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=end).collect();
                return Some(String::from_utf8_lossy(&line).trim_end().to_owned());
            }
            assert!(
                wait_readable(self.read.as_fd(), deadline),
                "no line within {BOUND:?}"
            );
            let mut bytes = [0; 256];
            let read = rustix::io::read(&self.read, &mut bytes).expect("the output");
            if read == 0 {
                return None;
            }
            self.pending.extend_from_slice(&bytes[..read]);
        }
    }
}

/// Whether `fd` became readable before `deadline`.
fn wait_readable(fd: BorrowedFd<'_>, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let timeout = Timespec::try_from(left).expect("a timeout");
        let mut fds = [PollFd::from_borrowed_fd(fd, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(ready) if ready > 0 => return true,
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => panic!("poll: {error}"),
        }
    }
}

/// Starts `sh -c script` in `seat`, its output to `stdout`, its errors to the test's.
fn spawn(seat: &mut Seat, script: &str, stdout: BorrowedFd<'_>) -> Started {
    let argv: Vec<OsString> = vec!["sh".into(), "-c".into(), script.into()];
    let environment = environment();
    let stderr = std::io::stderr();
    seat.spawn(&ProgramStart {
        argv: &argv,
        environment: &environment,
        cwd: None,
        stdout,
        stderr: stderr.as_fd(),
    })
    .expect("the program starts")
}

/// Reads `seat`'s reports until one `until` accepts, waiting at most [`BOUND`]: every report
/// read.
fn reports_until(seat: &mut Seat, mut until: impl FnMut(&Report) -> bool) -> Vec<Report> {
    let deadline = Instant::now() + BOUND;
    let mut reports = Vec::new();
    loop {
        let read = seat.read_reports().expect("the reports");
        let done = read.iter().any(&mut until);
        reports.extend(read);
        if done {
            return reports;
        }
        assert!(
            wait_readable(seat.reports(), deadline),
            "no such report within {BOUND:?}: {reports:?}"
        );
    }
}

/// Every pid `/proc` shows now.
fn all_pids() -> Vec<i32> {
    fs::read_dir("/proc")
        .expect("/proc")
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

/// A field of `/proc/<pid>/status`, such as `State` or `CapAmb`; none once it is gone.
fn status_field(pid: i32, field: &str) -> Option<String> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix(field)
            .and_then(|rest| rest.strip_prefix(':'))
            .map(|value| value.trim().to_owned())
    })
}

/// The processes of program `program` of `seat`, as Yuna sees them, those ended left out.
fn program_processes(seat: &Seat, program: u64) -> Vec<i32> {
    all_pids()
        .into_iter()
        .filter(|&pid| seat.member(pid) == Some(Member::Program(program)))
        .filter(|&pid| status_field(pid, "State").is_some_and(|state| !state.starts_with('Z')))
        .collect()
}

/// The name a process was started as, its `argv[0]` without its folder, empty once it is gone:
/// `/proc/<pid>/comm` is no help, coreutils' single binary setting it to its whole path.
fn command_name(pid: i32) -> String {
    let command_line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = command_line
        .split(|&byte| byte == 0)
        .next()
        .unwrap_or_default();
    let name = first
        .rsplit(|&byte| byte == b'/')
        .next()
        .unwrap_or_default();
    String::from_utf8_lossy(name).into_owned()
}

/// `(session, process group)` of `pid`, from `/proc/<pid>/stat`.
fn session_and_group(pid: i32) -> (i32, i32) {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("its stat");
    let fields: Vec<&str> = stat[stat.rfind(')').expect("a name") + 1..]
        .split_whitespace()
        .collect();
    (
        fields[3].parse().expect("a session"),
        fields[2].parse().expect("a group"),
    )
}

/// A pidfd of `pid`, none if it is gone already.
fn pidfd(pid: i32) -> Option<OwnedFd> {
    pidfd_open(Pid::from_raw(pid)?, PidfdFlags::empty()).ok()
}

/// The pids of `pidfds` still alive once [`BOUND`] has passed, or once none is.
fn still_alive_after_bound(pidfds: &[(i32, OwnedFd)]) -> Vec<i32> {
    let deadline = Instant::now() + BOUND;
    loop {
        let alive: Vec<i32> = pidfds
            .iter()
            .filter(|(_, pidfd)| !has_exited(pidfd.as_fd()).expect("polled"))
            .map(|&(pid, _)| pid)
            .collect();
        if alive.is_empty() || Instant::now() >= deadline {
            return alive;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_programs_pid_matches_its_proc_and_yuna_reads_its_own() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        // `read` and the redirection are the shell's own: /proc/self is the shell itself.
        let started = spawn(
            &mut seat,
            "read own rest < /proc/self/stat; echo \"$$ $own\"; exec sleep 1000",
            write.as_fd(),
        );
        drop(write);
        let line = read.line().expect("its pids");
        let (shell, proc_self) = line.split_once(' ').expect("two pids");
        assert_eq!(shell, proc_self, "{wanted:?}: $$ and /proc/self differ");
        // Yuna's pid of the program is another name of the same process: the last of its
        // NSpid, the innermost namespace's, is the program's own.
        let pid = started.pid.expect("a program that runs has its pid");
        let nspid = status_field(pid, "NSpid").expect("the program's NSpid");
        assert_eq!(nspid.split_whitespace().last(), Some(shell), "{wanted:?}");
        if wanted == Containment::Namespace {
            assert_ne!(pid.to_string(), shell, "Yuna's pid is the namespace's");
        } else {
            assert_eq!(pid.to_string(), shell);
        }
        assert_eq!(seat.member(pid), Some(Member::Program(started.program)));
        seat.kill();
    }
}

#[test]
fn a_program_that_exits_7_is_reported_exited_7_and_its_tree_ended() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, _read) = output();
        let started = spawn(&mut seat, "exit 7", write.as_fd());
        let reports = reports_until(&mut seat, |report| {
            matches!(report, Report::TreeEnded { .. })
        });
        assert_eq!(
            reports,
            [
                Report::ProgramEnded {
                    program: started.program,
                    end: End::Exited(7),
                },
                Report::TreeEnded {
                    program: started.program,
                },
            ],
            "{wanted:?}"
        );
        assert_eq!(seat.programs_alive(), 0);
        seat.kill();
    }
}

#[test]
fn a_program_that_exits_leaving_a_child_counts_until_the_child_ends() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        let started = spawn(&mut seat, "sleep 1000 & echo started", write.as_fd());
        assert_eq!(read.line().as_deref(), Some("started"));
        reports_until(&mut seat, |report| {
            *report
                == Report::ProgramEnded {
                    program: started.program,
                    end: End::Exited(0),
                }
        });
        assert_eq!(seat.programs_alive(), 1, "{wanted:?}: its child still runs");
        let left = program_processes(&seat, started.program);
        assert_eq!(left.len(), 1, "{wanted:?}: {left:?}");
        assert_eq!(command_name(left[0]), "sleep");
        seat.signal_program(started.program, Signal::KILL)
            .expect("its tree killed");
        reports_until(&mut seat, |report| {
            *report
                == Report::TreeEnded {
                    program: started.program,
                }
        });
        assert_eq!(seat.programs_alive(), 0, "{wanted:?}");
        seat.kill();
    }
}

#[test]
fn freezing_a_program_stops_its_whole_tree_the_setsid_escapee_included_and_thawing_continues_it() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        let started = spawn(
            &mut seat,
            "setsid sleep 1000 & sleep 1000 & echo started; wait",
            write.as_fd(),
        );
        assert_eq!(read.line().as_deref(), Some("started"));
        // The shell and its two sleeps, one in a session of its own.
        let deadline = Instant::now() + BOUND;
        let processes = loop {
            let processes = program_processes(&seat, started.program);
            let sleeps = processes
                .iter()
                .filter(|&&pid| command_name(pid) == "sleep")
                .count();
            if sleeps == 2 {
                break processes;
            }
            assert!(Instant::now() < deadline, "{wanted:?}: {processes:?}");
            std::thread::sleep(Duration::from_millis(20));
        };
        let sessions: Vec<i32> = processes
            .iter()
            .map(|&pid| session_and_group(pid).0)
            .collect();
        assert!(
            sessions.iter().any(|&session| session != sessions[0]),
            "{wanted:?}: one left the program's session: {sessions:?}"
        );

        seat.signal_program(started.program, Signal::STOP)
            .expect("frozen");
        for &pid in &processes {
            let state = status_field(pid, "State").expect("its state");
            assert!(state.starts_with('T'), "{wanted:?}: {pid} is {state}");
        }
        seat.signal_program(started.program, Signal::CONT)
            .expect("thawed");
        for &pid in &processes {
            let state = status_field(pid, "State").expect("its state");
            assert!(!state.starts_with('T'), "{wanted:?}: {pid} is {state}");
        }
        seat.kill();
    }
}

#[test]
fn a_seats_init_is_in_a_session_of_its_own_and_sigterm_leaves_it_running() {
    let own_group = rustix::process::getpgrp().as_raw_nonzero().get();
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let mut init_processes = vec![seat.first_pid()];
        if seat.init_pid() != seat.first_pid() {
            init_processes.push(seat.init_pid());
        }
        for &pid in &init_processes {
            let (session, group) = session_and_group(pid);
            assert_eq!(session, pid, "{wanted:?}: {pid} leads its own session");
            assert_ne!(
                group, own_group,
                "{wanted:?}: {pid} is outside the starter's group"
            );
            rustix::process::kill_process(Pid::from_raw(pid).expect("a pid"), Signal::TERM)
                .expect("SIGTERM sent");
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !has_exited(seat.init_pidfd()).expect("polled"),
            "{wanted:?}"
        );
        for &pid in &init_processes {
            assert!(
                status_field(pid, "State").is_some(),
                "{wanted:?}: {pid} runs"
            );
        }
        let (write, _read) = output();
        let started = spawn(&mut seat, "exit 3", write.as_fd());
        reports_until(&mut seat, |report| {
            *report
                == Report::ProgramEnded {
                    program: started.program,
                    end: End::Exited(3),
                }
        });
        seat.kill();
    }
}

#[test]
fn kill_minus_one_in_a_namespace_seat_spares_what_is_outside_it() {
    let Some(mut seat) = start(Containment::Namespace) else {
        return;
    };
    let mut outside = Command::new("sleep")
        .arg("1000")
        .spawn()
        .expect("a sleep outside the seat");
    let outside_pidfd = pidfd(outside.id().cast_signed()).expect("its pidfd");
    // Ended here, should the test fail first.
    let _outside = KillOnDrop(vec![outside_pidfd.try_clone().expect("a copy")]);
    // Told to go once its guardian has said that it started: killed before that, the guardian leaves
    // a start that failed.
    let (mut go, theirs) = UnixStream::pair().expect("a socket pair");
    let script = "sleep 1000 & read -r go <&1; kill -9 -1";
    let started = spawn(&mut seat, script, theirs.as_fd());
    go.write_all(b"go\n").expect("the program reads");
    // The program's guardian is among those killed: the init says its program ended.
    reports_until(&mut seat, |report| {
        *report
            == Report::TreeEnded {
                program: started.program,
            }
    });
    let outside_alive = !has_exited(outside_pidfd.as_fd()).expect("polled");
    let init_alive = !has_exited(seat.init_pidfd()).expect("polled");
    let _ = outside.kill();
    let _ = outside.wait();
    assert!(
        outside_alive,
        "kill -9 -1 in the seat reached a process outside it"
    );
    assert!(init_alive, "kill -9 -1 in the seat ended its init");
    let (write, _read) = output();
    let next = spawn(&mut seat, "exit 5", write.as_fd());
    reports_until(&mut seat, |report| {
        *report
            == Report::ProgramEnded {
                program: next.program,
                end: End::Exited(5),
            }
    });
    seat.kill();
}

/// Runs `sender` as a program of `seat`, beside another program that ignores the signals it sends:
/// once the sender has ended, the seat, its init, the other program and its guardian must all
/// live on, and the other program be counted alone.
fn signals_from_a_program_end_nothing(seat: &mut Seat, wanted: Containment, sender: &str) {
    let (write, mut read) = output();
    let other = spawn(
        seat,
        "trap '' USR1 USR2 HUP; echo started; exec sleep 1000",
        write.as_fd(),
    );
    assert_eq!(read.line().as_deref(), Some("started"), "{wanted:?}");
    let sending = spawn(seat, &format!("{sender}; echo sent"), write.as_fd());
    assert_eq!(read.line().as_deref(), Some("sent"), "{wanted:?}: {sender}");
    reports_until(seat, |report| {
        *report
            == Report::TreeEnded {
                program: sending.program,
            }
    });
    // Time for a process the signals reached to act on them, were it to.
    std::thread::sleep(Duration::from_millis(500));
    let reports = seat.read_reports().expect("its reports");
    assert!(reports.is_empty(), "{wanted:?}, {sender}: {reports:?}");
    assert!(
        !has_exited(seat.init_pidfd()).expect("polled"),
        "{wanted:?}, {sender}: the seat's init ended"
    );
    assert_eq!(seat.programs_alive(), 1, "{wanted:?}, {sender}");
    let guardian = all_pids()
        .into_iter()
        .find(|&pid| seat.member(pid) == Some(Member::Guardian(other.program)));
    assert!(
        guardian.is_some(),
        "{wanted:?}, {sender}: its guardian ended"
    );
    let processes = program_processes(seat, other.program);
    assert_eq!(processes.len(), 1, "{wanted:?}, {sender}: {processes:?}");
    let next = spawn(seat, "exit 2", write.as_fd());
    reports_until(seat, |report| {
        *report
            == Report::ProgramEnded {
                program: next.program,
                end: End::Exited(2),
            }
    });
}

#[test]
fn sigusr1_from_a_program_to_its_init_or_to_every_process_ends_nothing() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        // In tree mode, `kill -1` would reach every process of the user's session, and pid 1 is
        // the machine's: the program signals its own guardian, its parent.
        let sender = match wanted {
            Containment::Namespace => "kill -USR1 1; kill -USR1 -1",
            Containment::Tree => "kill -USR1 $PPID",
        };
        signals_from_a_program_end_nothing(&mut seat, wanted, sender);
        seat.kill();
    }
}

#[test]
fn other_signals_from_a_program_to_every_process_of_a_namespace_seat_end_nothing() {
    // Namespace mode alone: in tree mode `kill -1` would reach the user's whole session.
    let Some(mut seat) = start(Containment::Namespace) else {
        return;
    };
    signals_from_a_program_end_nothing(
        &mut seat,
        Containment::Namespace,
        "kill -USR2 -1; kill -HUP -1",
    );
    seat.kill();
}

#[test]
fn programs_that_end_at_once_never_end_the_seat() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        // In namespace mode, a program kills every other process of the seat every few
        // milliseconds, the guardians included, as each starts: a program is often reaped before
        // Yuna reads its pid, or its guardian killed before it answers. In tree mode `kill -1` would reach the
        // user's whole session: the programs end at once by themselves alone.
        if wanted == Containment::Namespace {
            spawn(
                &mut seat,
                "echo started; while :; do sleep 0.003; kill -9 -1; done",
                write.as_fd(),
            );
            assert_eq!(read.line().as_deref(), Some("started"));
        }
        let environment = environment();
        let argv: Vec<OsString> = vec!["true".into()];
        for round in 0..500 {
            let started = seat.spawn(&ProgramStart {
                argv: &argv,
                environment: &environment,
                cwd: None,
                stdout: write.as_fd(),
                stderr: write.as_fd(),
            });
            assert!(
                !has_exited(seat.init_pidfd()).expect("polled"),
                "{wanted:?}, round {round}: the seat ended: {started:?}"
            );
            if let Err(error) = started {
                // A guardian killed before it answered: the program may have run.
                assert!(
                    error.to_string().contains("guardian"),
                    "{wanted:?}, round {round}: {error}"
                );
            }
            seat.read_reports().expect("its reports");
        }
        seat.kill();
    }
}

/// The bound of a guardian's walks of its tree, for one request: 2 s (the crate's documentation).
const WALK_BOUND: Duration = Duration::from_secs(2);

#[test]
fn sigterm_and_its_sigcont_to_a_forking_program_are_answered_within_one_walks_bound() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        // A program that forks without pause, from three loops, and ignores SIGTERM: a walk of
        // its tree keeps finding new processes, so the walks run to their bound. In tree mode,
        // where a walk reads the machine's whole /proc, every walk does; in namespace mode, whose
        // /proc is small, two walks in a row may find none, and end them early.
        let started = spawn(
            &mut seat,
            "trap '' TERM; for loop in 1 2 3; do (while :; do sleep 0.05 & done) & done; \
             echo started; wait",
            write.as_fd(),
        );
        assert_eq!(read.line().as_deref(), Some("started"));
        let asked = Instant::now();
        let answer = seat.signal_program(started.program, Signal::TERM);
        let answered = asked.elapsed();
        seat.kill();
        if let Err(error) = &answer {
            assert!(error.to_string().contains("missed"), "{wanted:?}: {error}");
        }
        // The walk for SIGTERM and the one for its SIGCONT share one bound: a second's margin.
        assert!(
            answered < WALK_BOUND + Duration::from_secs(1),
            "{wanted:?}: answered after {answered:?}"
        );
    }
}

#[test]
fn terminating_a_seat_ends_its_programs_but_not_their_guardians_and_killing_it_ends_all() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        let ending = spawn(&mut seat, "echo started; exec sleep 1000", write.as_fd());
        assert_eq!(read.line().as_deref(), Some("started"));
        let staying = spawn(
            &mut seat,
            "trap '' TERM; echo started; exec sleep 1000",
            write.as_fd(),
        );
        assert_eq!(read.line().as_deref(), Some("started"));
        seat.signal_seat(SeatSignal::Terminate).expect("terminated");
        let reports = reports_until(&mut seat, |report| {
            *report
                == Report::TreeEnded {
                    program: ending.program,
                }
        });
        assert!(
            reports.contains(&Report::ProgramEnded {
                program: ending.program,
                end: End::Killed(Signal::TERM.as_raw()),
            }),
            "{wanted:?}: {reports:?}"
        );
        // The program that ignores SIGTERM runs on, and so does its guardian, which reports it.
        assert_eq!(seat.programs_alive(), 1, "{wanted:?}: {reports:?}");
        let guardian = all_pids()
            .into_iter()
            .find(|&pid| seat.member(pid) == Some(Member::Guardian(staying.program)));
        assert!(guardian.is_some(), "{wanted:?}: its guardian ended");
        assert!(
            !has_exited(seat.init_pidfd()).expect("polled"),
            "{wanted:?}"
        );

        let processes = program_processes(&seat, staying.program);
        let pidfds: Vec<(i32, OwnedFd)> = processes
            .iter()
            .chain(&guardian)
            .filter_map(|&pid| pidfd(pid).map(|pidfd| (pid, pidfd)))
            .collect();
        seat.signal_seat(SeatSignal::Kill).expect("killed");
        assert!(has_exited(seat.init_pidfd()).expect("polled"), "{wanted:?}");
        let alive = still_alive_after_bound(&pidfds);
        assert!(alive.is_empty(), "{wanted:?}: still running: {alive:?}");
        let reports = seat.read_reports().expect("its last reports");
        assert!(
            reports.contains(&Report::TreeEnded {
                program: staying.program
            }),
            "{wanted:?}: {reports:?}"
        );
        assert_eq!(seat.programs_alive(), 0);
    }
}

/// A process in a PID namespace nested in the seat's, as bwrap, Flatpak, Chromium's sandbox and
/// Steam's pressure-vessel make, is still its program's: the walk up its parents finds its
/// guardian. The program runs `unshare --user --pid --fork sleep`, whose sleep is the pid 1 of a
/// namespace of its own. In both modes.
#[test]
fn a_process_in_a_namespace_nested_in_its_seats_is_its_programs() {
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, _read) = output();
        let script = format!(
            "exec {} --user --pid --fork {} 1000",
            unshare().display(),
            absolute("sleep").display()
        );
        let started = spawn(&mut seat, &script, write.as_fd());
        let program = started.program;
        let unshare_pid = started.pid.expect("its pid");
        let deadline = Instant::now() + BOUND;
        let nested = loop {
            let sleeper = all_pids().into_iter().find(|&pid| {
                fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                    let fields: Vec<&str> = stat[stat.rfind(')').unwrap_or(0) + 1..]
                        .split_whitespace()
                        .collect();
                    fields.get(1) == Some(&unshare_pid.to_string().as_str())
                })
            });
            if let Some(sleeper) = sleeper.filter(|&pid| command_name(pid) == "sleep") {
                break Some(sleeper);
            }
            if Instant::now() >= deadline || seat.programs_alive() == 0 {
                break None;
            }
            let _ = seat.read_reports();
            std::thread::sleep(Duration::from_millis(20));
        };
        let Some(nested) = nested else {
            // The kernel refused a user namespace inside the seat's.
            seat.kill();
            skip_namespaces(&format!("{wanted:?}: unshare --user --pid ran no sleep"));
            continue;
        };
        let namespace_of = |pid: i32| {
            fs::metadata(format!("/proc/{pid}/ns/pid"))
                .map(|metadata| (metadata.dev(), metadata.ino()))
                .expect("its PID namespace")
        };
        let nested_apart = namespace_of(nested) != namespace_of(unshare_pid);
        let members = (seat.member(unshare_pid), seat.member(nested));
        seat.kill();
        assert!(
            nested_apart,
            "{wanted:?}: the sleep shares its program's namespace"
        );
        assert_eq!(
            members,
            (
                Some(Member::Program(program)),
                Some(Member::Program(program))
            ),
            "{wanted:?}"
        );
    }
}

#[test]
fn a_seat_started_from_a_thread_that_ends_is_ended() {
    for wanted in BOTH_MODES {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let Some(mut seat) = start(wanted) else {
                let _ = sender.send(None);
                return;
            };
            let (write, mut read) = output();
            let started = spawn(&mut seat, "sleep 1000 & echo started; wait", write.as_fd());
            assert_eq!(read.line().as_deref(), Some("started"));
            let mut pidfds = vec![(
                seat.first_pid(),
                seat.init_pidfd().try_clone_to_owned().expect("a copy"),
            )];
            for pid in [Some(seat.init_pid()), started.pid]
                .into_iter()
                .flatten()
                .chain(program_processes(&seat, started.program))
            {
                pidfds.extend(pidfd(pid).map(|pidfd| (pid, pidfd)));
            }
            // Forgotten, not dropped: only its thread's end may end it.
            std::mem::forget(seat);
            let _ = sender.send(Some(pidfds));
        })
        .join()
        .expect("the thread");
        let Some(pidfds) = receiver.recv().expect("its pidfds") else {
            continue;
        };
        assert!(pidfds.len() >= 4, "{wanted:?}: {pidfds:?}");
        let alive = still_alive_after_bound(&pidfds);
        // Ended here, should the test fail, rather than left running.
        let _seat = KillOnDrop(pidfds.into_iter().map(|(_, pidfd)| pidfd).collect());
        assert!(alive.is_empty(), "{wanted:?}: still running: {alive:?}");
    }
}

#[test]
fn a_program_too_long_to_ask_for_or_that_cannot_start_is_refused_and_the_seat_runs_on() {
    let Some(mut seat) = start(Containment::Tree) else {
        return;
    };
    let (write, _read) = output();
    let environment = environment();
    let program = |argv| ProgramStart {
        argv,
        environment: &environment,
        cwd: None,
        stdout: write.as_fd(),
        stderr: write.as_fd(),
    };
    // 200 KiB of arguments, over the bound of a request.
    let long: Vec<OsString> = vec!["true".into(), "x".repeat(200 * 1024).into()];
    let error = seat.spawn(&program(&long)).expect_err("over its bound");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    let missing: Vec<OsString> = vec!["/nonexistent/program".into()];
    let error = seat.spawn(&program(&missing)).expect_err("no such program");
    assert!(
        error.to_string().contains("/nonexistent/program"),
        "{error}"
    );
    assert_eq!(seat.programs_alive(), 0);
    let started = spawn(&mut seat, "exit 6", write.as_fd());
    reports_until(&mut seat, |report| {
        *report
            == Report::ProgramEnded {
                program: started.program,
                end: End::Exited(6),
            }
    });
    seat.kill();
}

#[test]
fn a_missing_init_and_one_of_another_build_are_refused_with_their_reason() {
    let missing = Path::new("/nonexistent/yuna-init");
    let error = Seat::start_with_init(missing, Containment::Tree).expect_err("refused");
    assert!(
        error.to_string().contains("/nonexistent/yuna-init"),
        "{error}"
    );

    // This test binary is not in the folder cargo puts yuna-init in.
    let error = Seat::start(Containment::Tree).expect_err("refused");
    let beside = std::env::current_exe()
        .expect("this binary")
        .with_file_name("yuna-init");
    assert!(
        error.to_string().contains(&*beside.to_string_lossy()),
        "{error}"
    );

    // An init of another build: its hello, written on the socket whose number is its second
    // argument, names another version.
    let script = write_script(
        "another-build",
        "eval \"printf '%s' 'yuna-init 0.0.0, protocol 0' >&$2\"",
    );
    let error = start_script(&script).expect_err("refused");
    let message = error.to_string();
    assert!(message.contains("another build"), "{message}");
    assert!(message.contains("yuna-init 0.0.0, protocol 0"), "{message}");
}

/// A script that stands for `yuna-init`, its body after `#!/usr/bin/env bash`, in a folder of
/// `name`'s under cargo's folder for the tests' files.
fn write_script(name: &str, body: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&folder).expect("its folder");
    let script = folder.join("yuna-init");
    // Bash, not `sh`: a fake init redirects the socket, a descriptor above 9, which dash, the `sh`
    // of Debian and Ubuntu, refuses ("Bad fd number").
    fs::write(&script, format!("#!/usr/bin/env bash\n{body}\n")).expect("the script");
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("executable");
    script
}

/// Starts a tree seat whose init is the script `script`. Another thread's fork may hold the
/// script open for writing until its exec, which fails the script's exec with ETXTBSY for a
/// moment: tried again then.
fn start_script(script: &Path) -> std::io::Result<Seat> {
    let mut tries = 0;
    loop {
        let started = Seat::start_with_init(script, Containment::Tree);
        tries += 1;
        match started {
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                std::thread::sleep(Duration::from_millis(20));
            }
            started => return started,
        }
    }
}

/// The variable that names the file a fake init writes its child's pid to.
const PID_FILE: &str = "YUNA_PROCESS_TEST_PID_FILE";

/// A script that runs this binary as a fake init of `kind`, its standard input the socket; and the
/// file it writes the pid of the child it starts to, for the kinds that start one.
fn fake_init(kind: &str) -> (PathBuf, PathBuf) {
    let binary = std::env::current_exe().expect("this binary");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-init-{kind}"));
    let pid_file = folder.join("child.pid");
    let _ = fs::remove_file(&pid_file);
    let script = write_script(
        &format!("fake-init-{kind}"),
        &format!(
            "export {HELPER_ROLE}='fake-init {kind}' {PID_FILE}='{}'\n\
             eval \"exec '{}' --exact helper --nocapture --test-threads=1 <&$2\"",
            pid_file.display(),
            binary.display()
        ),
    );
    (script, pid_file)
}

/// Processes SIGKILLed through their pidfds when dropped: what a test started that must not
/// outlive it, should it fail first.
struct KillOnDrop(Vec<OwnedFd>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for pidfd in &self.0 {
            let _ = rustix::process::pidfd_send_signal(pidfd, Signal::KILL);
        }
    }
}

/// The pidfd of the child a fake init wrote to `pid_file`.
fn fake_inits_child(pid_file: &Path) -> OwnedFd {
    let pid: i32 = fs::read_to_string(pid_file)
        .expect("the child's pid")
        .trim()
        .parse()
        .expect("a pid");
    pidfd(pid).expect("the child runs")
}

#[test]
fn a_tree_seat_ended_by_a_malformed_answer_leaves_no_process_under_its_init() {
    let (script, pid_file) = fake_init("malformed-with-child");
    let mut seat = start_script(&script).expect("the fake init starts");
    // Taken while the fake init lives, before anything is ended.
    let child = KillOnDrop(vec![fake_inits_child(&pid_file)]);
    let argv: Vec<OsString> = vec!["true".into()];
    let (write, _read) = output();
    let program = ProgramStart {
        argv: &argv,
        environment: &[],
        cwd: None,
        stdout: write.as_fd(),
        stderr: write.as_fd(),
    };
    let error = seat.spawn(&program).expect_err("a bad answer");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}");
    let alive = still_alive_after_bound(&[(0, child.0[0].try_clone().expect("a copy"))]);
    assert!(
        alive.is_empty(),
        "the process under the init outlived its seat"
    );
}

#[test]
fn a_hello_with_another_processs_pidfd_is_refused() {
    let (script, pid_file) = fake_init("foreign-pidfd");
    let error = start_script(&script).expect_err("refused");
    let _child = KillOnDrop(vec![fake_inits_child(&pid_file)]);
    assert!(error.to_string().contains("not of the process"), "{error}");
}

/// A slowed program's steps, sent unanswered, to an init that does not read them for a moment:
/// once its socket is full, a step is dropped and said so, and the seat runs on.
#[test]
fn an_unanswered_signal_to_an_init_whose_socket_is_full_is_dropped_and_the_seat_runs_on() {
    let (script, _) = fake_init("deaf");
    let mut seat = start_script(&script).expect("the fake init starts");
    let mut dropped = None;
    for _ in 0..1_000_000 {
        if let Err(error) = seat.send_program_signal(1, Signal::STOP) {
            dropped = Some(error);
            break;
        }
    }
    let dropped = dropped.expect("the socket fills");
    assert_eq!(dropped.kind(), std::io::ErrorKind::WouldBlock, "{dropped}");
    assert_eq!(seat.ended(), None, "one dropped step ended the seat");
    let again = seat
        .send_program_signal(1, Signal::CONT)
        .expect_err("still full");
    assert_eq!(again.kind(), std::io::ErrorKind::WouldBlock, "{again}");
    assert_eq!(seat.ended(), None);
}

#[test]
fn a_malformed_or_oversized_message_ends_the_seat_with_an_error_never_a_panic() {
    for kind in ["malformed", "oversized"] {
        let (script, _) = fake_init(kind);
        let mut seat = start_script(&script).expect("the fake init starts");
        let argv: Vec<OsString> = vec!["true".into()];
        let (write, _read) = output();
        let program = ProgramStart {
            argv: &argv,
            environment: &[],
            cwd: None,
            stdout: write.as_fd(),
            stderr: write.as_fd(),
        };
        let error = seat.spawn(&program).expect_err("a bad answer");
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::InvalidData,
            "{kind}: {error}"
        );
        assert!(
            has_exited(seat.init_pidfd()).expect("polled"),
            "{kind}: the init is ended"
        );
        let again = seat.spawn(&program).expect_err("the seat has ended");
        assert_eq!(
            again.kind(),
            std::io::ErrorKind::BrokenPipe,
            "{kind}: {again}"
        );
    }
}

/// A report read before a malformed message is never lost: the read that meets the malformed
/// message fails and ends the seat, and the next one gives the report, then the ends of the
/// programs the seat ran, none here.
#[test]
fn a_report_read_before_a_malformed_message_is_kept_for_the_next_read() {
    let (script, _) = fake_init("report-then-malformed");
    let mut seat = start_script(&script).expect("the fake init starts");
    assert!(
        wait_readable(seat.init_pidfd(), Instant::now() + BOUND),
        "the fake init never exited"
    );
    let error = seat.read_reports().expect_err("a malformed message");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}");
    let read = seat
        .read_reports()
        .expect("the seat has ended: nothing more to read");
    assert_eq!(read, [Report::TreeEnded { program: 7 }]);
}

/// The test's "Yuna", run as a child for the tests that kill it or run it in a user namespace:
/// a process group of its own, killed with its group when dropped.
struct Helper {
    child: Child,
    output: Option<BufReader<std::process::ChildStdout>>,
}

impl Helper {
    /// Runs this binary's [`helper`] as `role`, under `wrapper` (a command and its arguments,
    /// which run it), or directly.
    fn start(role: &str, wrapper: &[OsString]) -> Helper {
        let binary = std::env::current_exe().expect("this binary");
        let (program, arguments) = match wrapper.split_first() {
            Some((program, arguments)) => (program.clone(), arguments.to_vec()),
            None => (binary.clone().into_os_string(), Vec::new()),
        };
        let mut command = Command::new(program);
        command.args(arguments);
        if !wrapper.is_empty() {
            command.arg(&binary);
        }
        let mut child = command
            .args(["--exact", "helper", "--nocapture", "--test-threads=1"])
            .env(HELPER_ROLE, role)
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("the helper starts");
        let output = child.stdout.take().map(BufReader::new);
        Helper { child, output }
    }

    /// The helper's lines that start with a known mark, as `(mark, the rest)`, up to its line
    /// `done`: none if it ended first. Read once; waits at most [`BOUND`] twice over, for a
    /// helper that starts seats in a user namespace of its own.
    fn lines(&mut self) -> Option<Vec<(String, String)>> {
        let (sender, receiver) = mpsc::channel();
        let mut output = self.output.take().expect("the helper's output, read once");
        std::thread::spawn(move || {
            let mut lines = Vec::new();
            let mut line = String::new();
            while output.read_line(&mut line).unwrap_or(0) > 0 {
                let text = line.trim_end().to_owned();
                line.clear();
                if text == "done" {
                    let _ = sender.send(Some(lines));
                    return;
                }
                if let Some((mark, value)) = text.split_once(' ')
                    && [
                        "member",
                        "containment",
                        "refusal",
                        "second-refusal",
                        "capamb",
                        "program-capamb",
                        "skip",
                    ]
                    .contains(&mark)
                {
                    lines.push((mark.to_owned(), value.to_owned()));
                }
            }
            let _ = sender.send(None);
        });
        receiver
            .recv_timeout(BOUND * 2)
            .expect("the helper's lines")
    }

    fn pid(&self) -> i32 {
        self.child.id().cast_signed()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(group) = Pid::from_raw(self.pid()) {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
        let _ = self.child.wait();
    }
}

/// How the tests end the helper.
#[derive(Debug, Clone, Copy)]
enum Killing {
    /// SIGKILL to the helper alone.
    Process,
    /// SIGTERM to its process group, then SIGKILL 2 s later, as Codex ends an MCP server.
    Group,
}

/// Starts a helper with a seat contained as `wanted`, two programs under it, one a double fork
/// with `setsid` and `env -i` leaving a sleeper, then kills it as `killing` says: every process
/// of its seat must be gone within [`BOUND`].
fn a_killed_starter_leaves_nothing_of_its_seat(wanted: Containment, killing: Killing) {
    let mode = match wanted {
        Containment::Namespace => "namespace",
        Containment::Tree => "tree",
    };
    let mut helper = Helper::start(&format!("seat {mode}"), &[]);
    let lines = helper.lines().expect("the helper's seat");
    if let Some((_, why)) = lines.iter().find(|(mark, _)| mark == "skip") {
        skip_namespaces(why);
        return;
    }
    let members: Vec<i32> = lines
        .iter()
        .filter(|(mark, _)| mark == "member")
        .map(|(_, pid)| pid.parse().expect("a pid"))
        .collect();
    // Taken while the helper lives, so that each names its process and no later one.
    let pidfds: Vec<(i32, OwnedFd)> = members
        .iter()
        .filter_map(|&pid| pidfd(pid).map(|pidfd| (pid, pidfd)))
        .collect();
    let names: HashMap<i32, String> = members
        .iter()
        .map(|&pid| (pid, command_name(pid)))
        .collect();
    let sleeps = names.values().filter(|name| *name == "sleep").count();
    assert!(sleeps >= 2, "{wanted:?}: the two sleepers among {names:?}");
    assert!(
        names.values().any(|name| name == "yuna-init"),
        "{wanted:?}: the init among {names:?}"
    );

    let group = Pid::from_raw(helper.pid()).expect("its pid");
    match killing {
        Killing::Process => {
            rustix::process::kill_process(group, Signal::KILL).expect("SIGKILL sent");
        }
        Killing::Group => {
            rustix::process::kill_process_group(group, Signal::TERM).expect("SIGTERM sent");
            std::thread::sleep(Duration::from_secs(2));
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
    let alive = still_alive_after_bound(&pidfds);
    let left: Vec<(i32, &String)> = alive.iter().map(|pid| (*pid, &names[pid])).collect();
    assert!(
        left.is_empty(),
        "{wanted:?}, {killing:?}: still running: {left:?}"
    );
}

#[test]
fn a_starter_killed_by_sigkill_leaves_nothing_of_its_seat() {
    for wanted in BOTH_MODES {
        a_killed_starter_leaves_nothing_of_its_seat(wanted, Killing::Process);
    }
}

#[test]
fn a_starter_whose_process_group_is_killed_leaves_nothing_of_its_seat() {
    for wanted in BOTH_MODES {
        a_killed_starter_leaves_nothing_of_its_seat(wanted, Killing::Group);
    }
}

/// The `unshare` the tests make user namespaces with: the development shell's, else the search
/// path's.
fn unshare() -> PathBuf {
    std::env::var_os("YUNA_UNSHARE").map_or_else(|| absolute("unshare"), PathBuf::from)
}

/// Whether `unshare` with `options` runs `true`: a user namespace can be made here, as a test
/// needs. When not, its reason is printed, and it is a failure where namespaces are required.
fn unshare_works(options: &[OsString]) -> bool {
    let ran = Command::new(unshare())
        .args(options)
        .arg("true")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match ran {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            skip_namespaces(&format!(
                "unshare {options:?} true failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
            false
        }
        Err(error) => {
            skip_namespaces(&format!("unshare cannot run: {error}"));
            false
        }
    }
}

#[test]
fn a_programs_ambient_capabilities_are_cleared() {
    // A starter with every capability of its user namespace in its ambient set: without the
    // clearing, tree mode's programs would inherit them.
    let wrapper: Vec<OsString> = vec![
        unshare().into_os_string(),
        "--user".into(),
        "--map-current-user".into(),
        "--keep-caps".into(),
    ];
    if !unshare_works(&wrapper[1..]) {
        // Tested without the ambient capabilities: they are 0 anyway.
        let mut helper = Helper::start("capamb", &[]);
        let lines = helper.lines().expect("the helper's programs");
        for (mark, value) in &lines {
            if mark == "program-capamb" {
                assert!(value.ends_with(" 0000000000000000"), "{value}");
            }
        }
        return;
    }
    let mut helper = Helper::start("capamb", &wrapper);
    let lines = helper.lines().expect("the helper's programs");
    let own = lines
        .iter()
        .find(|(mark, _)| mark == "capamb")
        .map(|(_, value)| value.clone())
        .expect("the helper's own");
    assert_ne!(
        own, "0000000000000000",
        "the starter holds ambient capabilities"
    );
    let programs: Vec<&String> = lines
        .iter()
        .filter(|(mark, _)| mark == "program-capamb")
        .map(|(_, value)| value)
        .collect();
    assert!(!programs.is_empty(), "{lines:?}");
    for value in programs {
        assert!(value.ends_with(" 0000000000000000"), "{value}");
    }
}

/// Runs a helper that starts a namespace seat under `wrapper`, which makes the kernel refuse a
/// step: the seat runs in tree mode, and says why, which `expected` is part of.
fn a_refusal_gives_a_tree_seat(wrapper: &[OsString], expected: &str) {
    // `unshare` and its options alone, without the command it runs.
    let options: Vec<OsString> = wrapper[1..]
        .iter()
        .take_while(|argument| argument.to_string_lossy().starts_with("--"))
        .cloned()
        .collect();
    if !unshare_works(&options) {
        return;
    }
    let mut helper = Helper::start("refused", wrapper);
    let lines = helper.lines().expect("the helper's seat");
    let value = |wanted: &str| {
        lines
            .iter()
            .find(|(mark, _)| mark == wanted)
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };
    assert_eq!(value("containment"), "tree", "{lines:?}");
    assert!(value("refusal").contains(expected), "{lines:?}");
    assert_eq!(value("second-refusal"), value("refusal"), "{lines:?}");
}

#[test]
fn a_kernel_that_refuses_a_user_namespace_gives_a_tree_seat_that_says_why() {
    // No user namespace may be made inside this one.
    let wrapper: Vec<OsString> = vec![
        unshare().into_os_string(),
        "--user".into(),
        "--map-root-user".into(),
        "sh".into(),
        "-c".into(),
        "echo 0 > /proc/sys/user/max_user_namespaces && exec \"$0\" \"$@\"".into(),
    ];
    a_refusal_gives_a_tree_seat(&wrapper, "unshare");
}

#[test]
fn a_kernel_that_refuses_a_proc_mount_gives_a_tree_seat_that_says_why() {
    // A /proc partly covered, which the kernel refuses to mount again in a namespace of a user
    // namespace's (`mount_too_revealing`).
    let mount = unshare().with_file_name("mount");
    let mount = if mount.exists() {
        mount
    } else {
        absolute("mount")
    };
    let wrapper: Vec<OsString> = vec![
        unshare().into_os_string(),
        "--user".into(),
        "--map-root-user".into(),
        "--mount".into(),
        "sh".into(),
        "-c".into(),
        format!(
            "{} -t tmpfs none /proc/sys && exec \"$0\" \"$@\"",
            mount.display()
        )
        .into(),
    ];
    a_refusal_gives_a_tree_seat(&wrapper, "pid 1");
}

/// Not a test of its own: the "Yuna" the tests above run, as the role [`HELPER_ROLE`] names.
/// Without it, it returns at once. It prints its findings as marked lines, then `done`, then
/// waits to be killed, [`HELPER_LIFE`] at most.
#[test]
fn helper() {
    let Ok(role) = std::env::var(HELPER_ROLE) else {
        return;
    };
    // libtest's `test helper ... ` has no newline: the marked lines start on lines of their own.
    println!();
    // A seat the helper holds until it is killed: its thread lives that long.
    let _seat = match role.as_str() {
        "seat namespace" => helper_seat(Containment::Namespace),
        "seat tree" => helper_seat(Containment::Tree),
        "capamb" => helper_capamb(),
        "refused" => helper_refused(),
        "fake-init malformed" => helper_fake_init(FakeInit::Malformed),
        "fake-init oversized" => helper_fake_init(FakeInit::Oversized),
        "fake-init malformed-with-child" => helper_fake_init(FakeInit::MalformedWithChild),
        "fake-init foreign-pidfd" => helper_fake_init(FakeInit::ForeignPidfd),
        "fake-init report-then-malformed" => helper_fake_init(FakeInit::ReportThenMalformed),
        "fake-init deaf" => helper_fake_init(FakeInit::Deaf),
        other => panic!("no helper role {other}"),
    };
    println!("done");
    std::thread::sleep(HELPER_LIFE);
}

/// A seat, two programs, one a double fork leaving a sleeper; prints every process of the seat.
fn helper_seat(wanted: Containment) -> Option<Seat> {
    let Some(mut seat) = start(wanted) else {
        println!("skip the kernel refuses the namespaces");
        return None;
    };
    let (write, mut read) = output();
    spawn(&mut seat, "exec sleep 1000", write.as_fd());
    let script = format!(
        "setsid env -i {} -c '{} 1000 & echo started'",
        absolute("sh").display(),
        absolute("sleep").display()
    );
    let escapee = spawn(&mut seat, &script, write.as_fd());
    assert_eq!(read.line().as_deref(), Some("started"));
    // Its shells have ended, its sleeper left behind.
    let deadline = Instant::now() + BOUND;
    loop {
        let left = program_processes(&seat, escapee.program);
        if !left.is_empty() && left.iter().all(|&pid| command_name(pid) == "sleep") {
            break;
        }
        let names: Vec<String> = left.iter().map(|&pid| command_name(pid)).collect();
        assert!(Instant::now() < deadline, "{names:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    for pid in all_pids() {
        if seat.member(pid).is_some()
            && status_field(pid, "State").is_some_and(|state| !state.starts_with('Z'))
        {
            println!("member {pid}");
        }
    }
    Some(seat)
}

/// Prints its own ambient capabilities, then those of a program of a seat in each mode.
fn helper_capamb() -> Option<Seat> {
    let own = status_field(std::process::id().cast_signed(), "CapAmb").expect("its own");
    println!("capamb {own}");
    for wanted in BOTH_MODES {
        let Some(mut seat) = start(wanted) else {
            continue;
        };
        let (write, mut read) = output();
        spawn(&mut seat, "grep CapAmb /proc/self/status", write.as_fd());
        drop(write);
        let line = read.line().expect("its CapAmb");
        let value = line.strip_prefix("CapAmb:").expect("a CapAmb line").trim();
        println!("program-capamb {wanted:?} {value}");
        seat.kill();
    }
    None
}

/// Starts a namespace seat where the kernel refuses a step, and prints how it is contained, and
/// why.
fn helper_refused() -> Option<Seat> {
    let mut seat =
        Seat::start_with_init(Path::new(INIT), Containment::Namespace).expect("the seat starts");
    let containment = match seat.containment() {
        Containment::Namespace => "namespace",
        Containment::Tree => "tree",
    };
    println!("containment {containment}");
    println!("refusal {}", seat.refusal().unwrap_or(""));
    let (write, _read) = output();
    let started = spawn(&mut seat, "exit 4", write.as_fd());
    reports_until(&mut seat, |report| {
        *report
            == Report::ProgramEnded {
                program: started.program,
                end: End::Exited(4),
            }
    });
    seat.kill();
    // A second seat takes the refusal the first met, without asking the kernel again.
    let second =
        Seat::start_with_init(Path::new(INIT), Containment::Namespace).expect("the seat starts");
    println!("second-refusal {}", second.refusal().unwrap_or(""));
    Some(second)
}

/// The tag of the protocol's `Started`, alone: a message cut short.
const STARTED_CUT_SHORT: u8 = 12;

/// The protocol's `TreeEnded` of program 7: its tag, 16, then the program's id, little-endian.
const TREE_ENDED_7: [u8; 9] = [16, 7, 0, 0, 0, 0, 0, 0, 0];

/// What a fake init does wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeInit {
    /// It answers the first request with a message cut short.
    Malformed,
    /// It answers the first request with 5,000 bytes.
    Oversized,
    /// It starts a child first, a process under it, then answers with a message cut short.
    MalformedWithChild,
    /// Its hello carries the pidfd of a child of its, not its own.
    ForeignPidfd,
    /// Unasked, it reports a program's tree ended, then sends a message of an unknown tag, and
    /// exits.
    ReportThenMalformed,
    /// It reads no request, so that its socket fills: an init descheduled for a moment.
    Deaf,
}

/// A fake init, its standard input its socket: a hello of this build, with a pidfd, and its
/// readiness in tree mode, as `yuna-init` writes them; then, to the first request, a bad answer,
/// as `kind` says. The hello's text and the tags are the protocol's (`src/protocol.rs`),
/// repeated: a change of the protocol changes them there.
fn helper_fake_init(kind: FakeInit) -> Option<Seat> {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
    use std::io::IoSlice;
    use std::mem::MaybeUninit;

    let stdin = std::io::stdin();
    let socket = stdin.as_fd();
    let hello = format!("yuna-init {}, protocol 3", env!("CARGO_PKG_VERSION"));
    let me = pidfd_open(rustix::process::getpid(), PidfdFlags::empty()).expect("its pidfd");
    let mut hello_pidfd = me;
    if matches!(kind, FakeInit::MalformedWithChild | FakeInit::ForeignPidfd) {
        let child = Command::new("sleep")
            .arg("1000")
            .spawn()
            .expect("its child");
        let pid_file = std::env::var_os(PID_FILE).expect("the pid's file");
        fs::write(pid_file, child.id().to_string()).expect("its child's pid");
        if kind == FakeInit::ForeignPidfd {
            hello_pidfd = pidfd(child.id().cast_signed()).expect("its child's pidfd");
        }
        // Never waited for: Yuna kills this fake init, and the test its child, by its pidfd.
        std::mem::forget(child);
    }
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    let pidfds = [hello_pidfd.as_fd()];
    assert!(control.push(SendAncillaryMessage::ScmRights(&pidfds)));
    sendmsg(
        socket,
        &[IoSlice::new(hello.as_bytes())],
        &mut control,
        SendFlags::empty(),
    )
    .expect("its hello");
    // `Ready`, its tag 10, in tree mode, 1.
    rustix::io::write(socket, &[10, 1]).expect("its readiness");
    if kind == FakeInit::ReportThenMalformed {
        rustix::io::write(socket, &TREE_ENDED_7).expect("its report");
        rustix::io::write(socket, &[99]).expect("its malformed message");
        // Both wait on the socket once it has exited: the test reads them in one call.
        std::process::exit(0);
    }
    if kind == FakeInit::Deaf {
        // Ended by its seat's drop.
        std::thread::sleep(Duration::from_secs(1000));
    }
    assert!(wait_readable(socket, Instant::now() + BOUND), "a request");
    let mut request = vec![0; 256 * 1024];
    rustix::io::read(socket, &mut request).expect("the request");
    let oversized = [0; 5000];
    let answer: &[u8] = match kind {
        FakeInit::Oversized => &oversized,
        _ => &[STARTED_CUT_SHORT],
    };
    rustix::io::write(socket, answer).expect("its answer");
    None
}
