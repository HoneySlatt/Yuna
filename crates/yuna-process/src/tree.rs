//! A tree of processes as `/proc` shows it, and its signalling: what a guardian does to its
//! program's tree, and a seat's init in tree mode to the whole seat. Yuna reads its own tree
//! through it too ([`living_under`]): the processes it ends when it stops, those of its seats
//! apart, and every one of them on its fatal path.
//!
//! A process is named by its pid and its start time, in clock ticks since the machine booted:
//! a pid another process takes later starts at another tick. A signal goes through a pidfd opened
//! on the process the walk found, checked to be that very process by its start time, so that it
//! never reaches a process that took a freed pid. The walk is made again until it finds no
//! process left to signal, so that a process forked during it is caught: for SIGSTOP, until every
//! process shows stopped; for SIGKILL, until none is left. A walk reads the tree alone, through
//! each process's `children` files, so that it costs a few reads whatever else runs; on a
//! kernel without them, the whole of `/proc`.
//!
//! A `children` file can skip a living child: the kernel lists a parent's children by their
//! place in its list, and a sibling listed before it that is reaped while the file is read moves
//! the others up (`get_children_pid`, `fs/proc/array.c`); a process whose parent ends while the
//! walk reads is moved to a subreaper the walk may have read already. So the reading that decides
//! that nothing is left reads the whole of `/proc`, where a process that lives through the whole
//! reading is never missed: the last walk of a signal ([`Finish::Confirmed`]), and
//! [`living_under_confirmed`] when the `children` files show none.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};

use crate::process::fields_after_name;

/// How long the walks of one request go on, at most, SIGTERM's and its SIGCONT's together: a
/// process held in the kernel, by a driver or a dead mount, may never stop, and a tree that never
/// stops forking always has a new process.
pub(crate) const TREE_SIGNAL_BOUND: Duration = Duration::from_secs(2);

/// How long a walk that waits for its processes rests between two readings of `/proc`.
const WALK_PAUSE: Duration = Duration::from_millis(1);

/// How a tree's signalling decides that it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Finish {
    /// Its last walk reads the whole of `/proc`, which a `children` file's skip cannot fool: what
    /// a request answered, and a tree's ending, use.
    Confirmed,
    /// Its walks read the `children` files alone: a slowed program's stops and continues, each
    /// followed by the next within a period, which catches what one missed. Confirmed, each would
    /// read the machine's whole `/proc` in tree mode, twice a period.
    Unconfirmed,
}

/// A process as `/proc/<pid>/stat` gives it: its pid and its start name it, as no later
/// process that takes its pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    /// Its pid, in the PID namespace of the `/proc` read.
    pub pid: i32,
    /// Its parent's pid.
    pub parent: i32,
    /// Its state's letter: `R`, `S`, `D`, `T` stopped, `t` stopped by a tracer, `Z` a zombie…
    pub state: u8,
    /// When it started, in clock ticks since the machine booted.
    pub started: u64,
}

impl Process {
    /// Whether it is stopped, by a signal or by a tracer.
    pub fn is_stopped(&self) -> bool {
        matches!(self.state, b'T' | b't')
    }

    /// Whether its exit is done: a zombie, or a process being reaped.
    pub fn has_ended(&self) -> bool {
        matches!(self.state, b'Z' | b'X')
    }

    /// Whether this very process still runs now: its pid shows a process of the same start, whose
    /// exit is not done.
    pub fn still_runs(&self) -> bool {
        read_process(self.pid).is_some_and(|now| now.started == self.started && !now.has_ended())
    }

    /// Sends `signal` to this very process, through a pidfd checked to name it, never to another
    /// that took its pid since it was read: whether it got it.
    pub fn signal(&self, signal: Signal) -> bool {
        matches!(send_checked(self, signal), Delivery::Delivered)
    }
}

/// Process `pid` as `/proc/<pid>/stat` gives `stat`: none for a line that is not one.
pub(crate) fn parse_process(pid: i32, stat: &str) -> Option<Process> {
    let fields: Vec<&str> = fields_after_name(stat)?.collect();
    // After the name: state, ppid, then seventeen fields up to the start time.
    let state = *fields.first()?.as_bytes().first()?;
    Some(Process {
        pid,
        state,
        parent: fields.get(1)?.parse().ok()?,
        started: fields.get(19)?.parse().ok()?,
    })
}

/// Process `pid` as this process's `/proc` shows it now; none once it is gone.
pub fn read_process(pid: i32) -> Option<Process> {
    parse_process(pid, &fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Every process under `root`, `root` left out, those whose exit is done left out too, as
/// `/proc` shows them now; the processes of `apart` and every one under them left out too. A
/// process forked as it reads may be missed, and the answer may be stale by the time it is used.
///
/// It reads the tree alone, each process's children as its tasks' `children` files give them,
/// so that a walk costs a few reads whatever runs on the machine; where the kernel gives no such
/// file (one built without `CONFIG_PROC_CHILDREN`), it reads the whole of `/proc`. A `children`
/// file may skip a living process while its siblings end as it is read (the module's
/// documentation): a caller that decides from it that none is left reads
/// [`living_under_confirmed`] instead.
pub fn living_under(root: i32, apart: &[i32]) -> Vec<Process> {
    if has_children_files() {
        living_under_by_children(root, apart)
    } else {
        living_under_by_scan(root, apart)
    }
}

/// [`living_under`], read again from the whole of `/proc` when the `children` files show none
/// left: a process the `children` files skipped as its siblings ended is found then, so that an
/// empty answer holds every process that lived through the reading. A non-empty one may still
/// lack such a process: its caller reads again once it has ended those it found.
pub fn living_under_confirmed(root: i32, apart: &[i32]) -> Vec<Process> {
    let found = living_under(root, apart);
    if found.is_empty() && has_children_files() {
        living_under_by_scan(root, apart)
    } else {
        found
    }
}

/// Whether the kernel gives each task's `children` file.
fn has_children_files() -> bool {
    fs::metadata("/proc/thread-self/children").is_ok()
}

/// [`living_under`], read through each process's tasks' `children` files. A child whose parent
/// is no longer the one that listed it, reparented between two reads, is left for its new
/// parent's turn.
fn living_under_by_children(root: i32, apart: &[i32]) -> Vec<Process> {
    let mut under = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut to_visit = vec![root];
    while let Some(parent) = to_visit.pop() {
        for pid in children_of(parent) {
            if apart.contains(&pid) || !seen.insert(pid) {
                continue;
            }
            let Some(process) = read_process(pid).filter(|process| process.parent == parent) else {
                continue;
            };
            to_visit.push(pid);
            if !process.has_ended() {
                under.push(process);
            }
        }
    }
    under
}

/// The pids of the children of process `pid`, as each of its tasks' `children` file lists them:
/// none once it is gone.
fn children_of(pid: i32) -> Vec<i32> {
    let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for task in tasks.flatten() {
        let Ok(listed) = fs::read_to_string(task.path().join("children")) else {
            continue;
        };
        children.extend(
            listed
                .split_whitespace()
                .filter_map(|child| child.parse::<i32>().ok()),
        );
    }
    children
}

/// [`living_under`], read from the whole of `/proc` at once: a process that lives through the
/// whole reading is never missed.
pub(crate) fn living_under_by_scan(root: i32, apart: &[i32]) -> Vec<Process> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut children: HashMap<i32, Vec<Process>> = HashMap::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        if let Some(process) = read_process(pid) {
            children.entry(process.parent).or_default().push(process);
        }
    }
    let mut under = Vec::new();
    let mut to_visit = vec![root];
    while let Some(parent) = to_visit.pop() {
        for &process in children.get(&parent).into_iter().flatten() {
            if apart.contains(&process.pid) {
                continue;
            }
            to_visit.push(process.pid);
            if !process.has_ended() {
                under.push(process);
            }
        }
    }
    under
}

/// What became of one signal.
enum Delivery {
    /// The process got it.
    Delivered,
    /// The process is gone, or its pid is another's now.
    Gone,
    /// The kernel refused it: a process of another user's, such as a setuid program's in tree
    /// mode.
    Refused,
}

/// Sends `signal` to `process`, through a pidfd checked to name it.
fn send_checked(process: &Process, signal: Signal) -> Delivery {
    let Some(pid) = Pid::from_raw(process.pid) else {
        return Delivery::Gone;
    };
    let Ok(pidfd) = pidfd_open(pid, PidfdFlags::empty()) else {
        return Delivery::Gone;
    };
    // The pid named this process when `/proc` was read; the pidfd names whoever holds it now,
    // the same process only if it started at the same tick.
    match read_process(process.pid) {
        Some(now) if now.started == process.started => {}
        _ => return Delivery::Gone,
    }
    match pidfd_send_signal(&pidfd, signal) {
        Ok(()) => Delivery::Delivered,
        Err(Errno::SRCH) => Delivery::Gone,
        Err(_) => Delivery::Refused,
    }
}

/// Sends `signal` to every process under `root`, `root` left out, through pidfds checked to name
/// them, walking `/proc` again until two walks in a row find no process left unsignalled; for
/// SIGSTOP, until they find every one stopped; for SIGKILL, until they find none. Two, not one: a
/// process forked as a walk read `/proc`, after its parent's entry, is missed by that walk alone.
/// [`Finish::Confirmed`], the second reads the whole of `/proc`, which a `children` file's skip
/// cannot fool. Returns how many it missed at `deadline`: those the kernel refused, and for
/// SIGSTOP those not stopped, for SIGKILL those still alive, for any signal those that kept
/// appearing.
pub(crate) fn signal_tree(root: i32, signal: Signal, deadline: Instant, finish: Finish) -> u32 {
    let mut signalled: HashSet<(i32, u64)> = HashSet::new();
    let mut refused: HashSet<(i32, u64)> = HashSet::new();
    let mut quiet_walks = 0;
    loop {
        let living = if finish == Finish::Confirmed && quiet_walks == 1 {
            living_under_by_scan(root, &[])
        } else {
            living_under(root, &[])
        };
        let mut new = 0;
        for process in &living {
            let key = (process.pid, process.started);
            if signalled.contains(&key) || refused.contains(&key) {
                continue;
            }
            match send_checked(process, signal) {
                Delivery::Delivered => {
                    signalled.insert(key);
                    new += 1;
                }
                Delivery::Gone => {}
                Delivery::Refused => {
                    refused.insert(key);
                }
            }
        }
        let ours = || {
            living
                .iter()
                .filter(|process| !refused.contains(&(process.pid, process.started)))
        };
        let unfinished = match signal {
            Signal::STOP => ours().filter(|process| !process.is_stopped()).count(),
            Signal::KILL => ours().count(),
            _ => new,
        };
        if new == 0 && unfinished == 0 {
            quiet_walks += 1;
            if quiet_walks == 2 {
                return count(refused.len());
            }
        } else {
            quiet_walks = 0;
        }
        if Instant::now() >= deadline {
            return count(refused.len() + unfinished);
        }
        if new == 0 {
            // Waiting for the kernel to stop or end the processes signalled, or to confirm.
            std::thread::sleep(WALK_PAUSE);
        }
    }
}

/// Sends a program's tree, or a seat's, a signal as [`signal_tree`] does, finished as `finish`
/// says, within [`TREE_SIGNAL_BOUND`] in all: after SIGTERM, SIGCONT too, as systemd does, so that
/// a stopped process acts on SIGTERM at once rather than at SIGKILL, the two walks sharing the
/// bound.
pub(crate) fn signal_tree_then_continue(root: i32, signal: Signal, finish: Finish) -> u32 {
    let deadline = Instant::now() + TREE_SIGNAL_BOUND;
    let missed = signal_tree(root, signal, deadline, finish);
    if signal == Signal::TERM {
        return missed + signal_tree(root, Signal::CONT, deadline, finish);
    }
    missed
}

/// `count` as a `u32`, saturated.
fn count(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_gives_its_state_parent_and_start() {
        let line = "42 (a b) c)) S 7 40 41 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 12345 999";
        assert_eq!(
            parse_process(42, line),
            Some(Process {
                pid: 42,
                parent: 7,
                state: b'S',
                started: 12345,
            })
        );
        assert_eq!(parse_process(43, "43 (z) Z 1 43"), None);
        assert_eq!(parse_process(44, "no parenthesis"), None);
    }

    #[test]
    fn this_process_reads_as_itself_and_its_tree_holds_its_child() {
        let me = std::process::id().cast_signed();
        let process = read_process(me).expect("this process");
        assert_eq!(process.pid, me);
        assert!(!process.is_stopped());
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep starts");
        let pid = child.id().cast_signed();
        let under = living_under(me, &[]);
        let apart = living_under(me, &[pid]);
        let _ = child.kill();
        let _ = child.wait();
        assert!(under.iter().any(|process| process.pid == pid), "{under:?}");
        assert!(!apart.iter().any(|process| process.pid == pid), "{apart:?}");
    }

    /// The two readings find the same tree: a shell's background sleeps and its own child, the
    /// sleeps kept apart in the second reading.
    #[test]
    fn the_children_files_and_the_whole_of_proc_give_the_same_tree() {
        let mut shell = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & sleep 30 & echo ready; wait"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("sh starts");
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(shell.stdout.take().expect("its output")),
            &mut line,
        )
        .expect("its readiness");
        let me = std::process::id().cast_signed();
        let pids = |found: Vec<Process>| {
            let mut pids: Vec<i32> = found.iter().map(|process| process.pid).collect();
            pids.sort_unstable();
            pids
        };
        // Under the shell alone: the test's other threads start children of this process.
        let shell_pid = shell.id().cast_signed();
        let by_children = pids(living_under_by_children(shell_pid, &[]));
        let by_scan = pids(living_under_by_scan(shell_pid, &[]));
        let apart = pids(living_under_by_children(me, &[shell_pid]));
        let _ = shell.kill();
        let _ = shell.wait();
        assert_eq!(by_scan.len(), 2, "the shell's sleeps: {by_scan:?}");
        if fs::metadata("/proc/thread-self/children").is_ok() {
            assert_eq!(by_children, by_scan);
        }
        assert!(
            !apart.contains(&shell_pid) && !by_scan.iter().any(|pid| apart.contains(pid)),
            "{apart:?}"
        );
    }

    #[test]
    fn this_process_is_not_its_own_descendant() {
        let me = std::process::id().cast_signed();
        assert!(
            !living_under(me, &[])
                .iter()
                .any(|process| process.pid == me)
        );
    }

    #[test]
    fn a_process_still_runs_until_it_ends_and_its_start_names_it() {
        let me = read_process(std::process::id().cast_signed()).expect("this process");
        assert!(me.still_runs());
        let other = Process {
            started: me.started + 1,
            ..me
        };
        assert!(!other.still_runs(), "another start is another process");
    }
}
