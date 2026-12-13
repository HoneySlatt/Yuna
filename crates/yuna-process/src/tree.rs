//! A tree of processes as `/proc` shows it, and its signalling: what a guardian does to its
//! program's tree, and a seat's init in tree mode to the whole seat.
//!
//! A process is named by its pid and its start time, in clock ticks since the machine booted:
//! a pid another process takes later starts at another tick. A signal goes through a pidfd opened
//! on the process the walk found, checked to be that very process by its start time, so that it
//! never reaches a process that took a freed pid. The walk is made again until it finds no
//! process left to signal, so that a process forked during it is caught: for SIGSTOP, until every
//! process shows stopped; for SIGKILL, until none is left.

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

/// A process as `/proc/<pid>/stat` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Process {
    pub pid: i32,
    pub parent: i32,
    /// Its state's letter: `R`, `S`, `D`, `T` stopped, `t` stopped by a tracer, `Z` a zombie…
    pub state: u8,
    /// When it started, in clock ticks since the machine booted.
    pub started: u64,
}

impl Process {
    /// Whether it is stopped, by a signal or by a tracer.
    pub(crate) fn is_stopped(&self) -> bool {
        matches!(self.state, b'T' | b't')
    }

    /// Whether its exit is done: a zombie, or a process being reaped.
    fn has_ended(&self) -> bool {
        matches!(self.state, b'Z' | b'X')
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
pub(crate) fn read_process(pid: i32) -> Option<Process> {
    parse_process(pid, &fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// Every process under `root`, `root` left out, those whose exit is done left out too, as
/// `/proc` shows them now.
pub(crate) fn living_under(root: i32) -> Vec<Process> {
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
/// Returns how many it missed at `deadline`: those the kernel refused, and for SIGSTOP those not
/// stopped, for SIGKILL those still alive, for any signal those that kept appearing.
pub(crate) fn signal_tree(root: i32, signal: Signal, deadline: Instant) -> u32 {
    let mut signalled: HashSet<(i32, u64)> = HashSet::new();
    let mut refused: HashSet<(i32, u64)> = HashSet::new();
    let mut quiet_walks = 0;
    loop {
        let living = living_under(root);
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

/// Sends a program's tree, or a seat's, a signal as [`signal_tree`] does, within
/// [`TREE_SIGNAL_BOUND`] in all: after SIGTERM, SIGCONT too, as systemd does, so that a stopped
/// process acts on SIGTERM at once rather than at SIGKILL, the two walks sharing the bound.
pub(crate) fn signal_tree_then_continue(root: i32, signal: Signal) -> u32 {
    let deadline = Instant::now() + TREE_SIGNAL_BOUND;
    let missed = signal_tree(root, signal, deadline);
    if signal == Signal::TERM {
        return missed + signal_tree(root, Signal::CONT, deadline);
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
        let under = living_under(me);
        let _ = child.kill();
        let _ = child.wait();
        assert!(under.iter().any(|process| process.pid == pid), "{under:?}");
    }
}
