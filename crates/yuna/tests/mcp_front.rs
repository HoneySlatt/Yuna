//! `yuna mcp`'s front with real processes: a Yuna for each seat, and what the trouble of one does
//! to the others and to the client
//! ([ADR-0222](../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).
//! What a seat's Yuna does is tested on it alone, without the front (`mcp.rs`), and what the front
//! decides on its model, without a process (`src/mcp/front/model/tests.rs`).

#![allow(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]

#[path = "common/folders.rs"]
mod folders;
#[path = "common/renderer.rs"]
mod renderer;
#[path = "common/tool_result.rs"]
mod tool_result;

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use folders::fresh_folder;
use renderer::{draw_with_test_renderer, test_renderer};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use yuna::RendererKind;
use yuna_bench::procfs::Proc;

/// The longest a step may take: a debug build of Yuna starts llvmpipe, and CI's runners are slow.
const PATIENCE: Duration = Duration::from_secs(60);

/// A `yuna mcp`, and its folder: its runtime folder, its `TMPDIR` and its log.
struct Front {
    child: Child,
    input: Option<ChildStdin>,
    replies: mpsc::Receiver<Value>,
    /// Held, it keeps the client from reading more than one reply.
    reading: Arc<Mutex<()>>,
    folder: PathBuf,
    next_id: u64,
}

impl Front {
    fn start(name: &str) -> Front {
        Front::start_with(name, &[], &[])
    }

    /// Starts `yuna mcp` with `options` and `variables` beside the tests' own.
    fn start_with(name: &str, options: &[&str], variables: &[(&str, &str)]) -> Front {
        let folder = fresh_folder(&format!("front-{name}"));
        for inner in ["runtime", "tmp"] {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(folder.join(inner))
                .expect("a runtime folder and a temporary one");
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_yuna"));
        command.args(["mcp", "--output", "640x480@60,1"]);
        draw_with_test_renderer(&mut command);
        let mut child = command
            .args(options)
            .env("XDG_RUNTIME_DIR", folder.join("runtime"))
            .env("TMPDIR", folder.join("tmp"))
            .env("YUNA_LOG", "info")
            .envs(variables.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(folder.join("yuna.log")).expect("Yuna's log"))
            .spawn()
            .expect("the yuna binary runs");
        let stdout = child.stdout.take().expect("its standard output");
        let (sender, replies) = mpsc::channel();
        let reading = Arc::new(Mutex::new(()));
        let may_read = Arc::clone(&reading);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                drop(may_read.lock());
                let Ok(line) = line else { return };
                let reply: Value = serde_json::from_str(&line).unwrap_or_else(|_| {
                    panic!("standard output holds a line that is not MCP: {line:?}")
                });
                if sender.send(reply).is_err() {
                    return;
                }
            }
        });
        Front {
            input: child.stdin.take(),
            child,
            replies,
            reading,
            folder,
            next_id: 1,
        }
    }

    fn send_message(&mut self, message: &Value) {
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{message}").expect("the message is sent");
    }

    /// Sends a call of a tool in 2026-07-28; returns its id.
    fn send(&mut self, tool: &str, arguments: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_message(&json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
                "name": tool,
                "arguments": arguments,
            }
        }));
        id
    }

    /// The next reply, which must be to request `id`: a result, its JSON parsed under `json`, or
    /// a failure.
    fn result_of(&mut self, id: u64) -> Value {
        let reply = self
            .replies
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("no reply to request {id}\n{}", self.log()));
        assert_eq!(reply["id"], json!(id), "{reply}\n{}", self.log());
        tool_result::with_json(reply["result"].clone())
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let id = self.send(tool, arguments);
        self.result_of(id)
    }

    /// Calls a tool that must succeed; gives its JSON.
    fn done(&mut self, tool: &str, arguments: Value) -> Value {
        let result = self.call(tool, arguments);
        assert_eq!(result["isError"], json!(false), "{result}\n{}", self.log());
        result["json"].clone()
    }

    /// Calls a tool that must fail; gives its text.
    fn refused(&mut self, tool: &str, arguments: Value) -> String {
        failure(&self.call(tool, arguments))
    }

    /// Creates a seat; gives its handle and its Yuna's pid.
    fn seat(&mut self) -> (u64, u32) {
        let seat = self.done("seat", json!({"action": "create"}));
        let pid = seat["pid"].as_u64().expect("its Yuna's pid");
        (seat["seat"].as_u64().expect("a handle"), pid as u32)
    }

    /// Starts `sleep` on `seat`; gives its pid.
    fn sleeper(&mut self, seat: u64) -> u32 {
        let started = self.done(
            "spawn",
            json!({"action": "start", "seat": seat, "command": ["sleep", "600"]}),
        );
        started["program"]["pid"].as_u64().expect("a pid") as u32
    }

    fn log(&self) -> String {
        fs::read_to_string(self.folder.join("yuna.log")).unwrap_or_default()
    }

    /// The folders and files left in its runtime folder and its temporary one.
    fn left(&self) -> Vec<PathBuf> {
        ["runtime", "tmp"]
            .iter()
            .flat_map(|inner| fs::read_dir(self.folder.join(inner)).expect("its folder"))
            .map(|entry| entry.expect("an entry").path())
            .collect()
    }

    fn wait(&mut self) -> ExitStatus {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().expect("the process is waited for") {
                return status;
            }
            assert!(
                Instant::now() < until,
                "yuna mcp did not stop\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A failed result's text.
fn failure(result: &Value) -> String {
    assert_eq!(result["isError"], json!(true), "{result}");
    result["content"][0]["text"]
        .as_str()
        .expect("a text")
        .to_owned()
}

fn signal(pid: u32, signal: Signal) {
    let pid = Pid::from_raw(pid as i32).expect("a pid");
    kill_process(pid, signal).expect("a process of the test's");
}

/// Whether `pid` runs: neither gone nor a zombie, its threads included. One whose first thread
/// ended before the others still holds its files, its folders' locks among them.
fn runs(pid: u32) -> bool {
    let over = |status: &str| status.contains("\nState:\tZ") || status.contains("\nState:\tX");
    Proc::system()
        .status(pid)
        .is_some_and(|status| !over(&status) || !status.lines().any(|line| line == "Threads:\t1"))
}

fn wait_until_gone(pids: &BTreeSet<u32>) {
    let until = Instant::now() + PATIENCE;
    while pids.iter().any(|&pid| runs(pid)) {
        let left: Vec<_> = pids
            .iter()
            .filter(|&&pid| runs(pid))
            .map(|&pid| (pid, Proc::system().command_line(pid)))
            .collect();
        assert!(Instant::now() < until, "still running: {left:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `root` and every process under it.
fn tree(root: u32) -> BTreeSet<u32> {
    let system = Proc::system();
    let parents: Vec<(u32, u32)> = system
        .pids()
        .into_iter()
        .filter_map(|pid| Some((pid, system.stat(pid)?.0)))
        .collect();
    let mut tree = BTreeSet::from([root]);
    loop {
        let more: Vec<u32> = parents
            .iter()
            .filter(|(pid, parent)| tree.contains(parent) && !tree.contains(pid))
            .map(|&(pid, _)| pid)
            .collect();
        if more.is_empty() {
            return tree;
        }
        tree.extend(more);
    }
}

/// Nothing starts before a seat is created; then each seat has its Yuna, whose pid it gives, and
/// ids of its own, that another seat refuses.
#[test]
fn each_seat_has_a_yuna_of_its_own_and_ids_of_its_own() {
    let mut front = Front::start("apart");
    front.send_message(
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params":
        {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "a-test"}}}),
    );
    let hello = front.replies.recv_timeout(PATIENCE).expect("a reply");
    assert_eq!(hello["result"]["protocolVersion"], json!("2025-11-25"));
    assert_eq!(tree(front.child.id()).len(), 1, "a process with no seat");
    let (first, first_pid) = front.seat();
    let (second, second_pid) = front.seat();
    assert_eq!((first, second), (2, 3));
    assert!(tree(front.child.id()).is_superset(&BTreeSet::from([first_pid, second_pid])));
    assert_ne!(first_pid, second_pid);
    let list = front.done("seat", json!({"action": "list"}));
    assert_eq!(list["seats"][0]["pid"], json!(first_pid), "{list}");
    assert_eq!(list["seats"][1]["pid"], json!(second_pid), "{list}");
    assert_eq!(list["seats"][0]["outputs"][0]["id"], json!(1), "{list}");
    assert_eq!(
        list["seats"][1]["outputs"][0]["id"],
        json!(1_000_001),
        "{list}"
    );
    let refused = front.refused(
        "outputs",
        json!({"action": "remove", "seat": first, "output": 1_000_001}),
    );
    assert!(refused.contains("1000001"), "{refused}");
    // The client's name once, by the front alone.
    assert_eq!(front.log().matches("the MCP client").count(), 1);
    // A request without `_meta`, after `initialize`: the seat's Yuna answers it in its revision.
    front.send_message(
        &json!({"jsonrpc": "2.0", "id": "old", "method": "tools/call", "params":
        {"name": "clock", "arguments": {"action": "now", "seat": second}}}),
    );
    let reply = front.replies.recv_timeout(PATIENCE).expect("a reply");
    assert_eq!(reply["id"], json!("old"));
    assert_eq!(reply["result"]["isError"], json!(false), "{reply}");
    assert!(reply["result"].get("resultType").is_none(), "{reply}");
    drop(front.input.take());
    assert!(front.wait().success(), "{}", front.log());
    assert_eq!(front.left(), Vec::<PathBuf>::new());
}

/// Several seats each step a manual clock of their own.
#[test]
fn each_seat_steps_its_own_manual_clock() {
    let mut front = Front::start_with("clocks", &["--manual-clock"], &[]);
    let (first, _) = front.seat();
    front.done("clock", json!({"action": "advance", "by_ms": 1}));
    let (second, _) = front.seat();
    let refused = front.refused("clock", json!({"action": "now"}));
    assert!(refused.contains("2, 3"), "{refused}");
    let now = |front: &mut Front, seat: u64| {
        front.done("clock", json!({"action": "now", "seat": seat}))["now_ns"]
            .as_u64()
            .expect("a time")
    };
    let before = (now(&mut front, first), now(&mut front, second));
    front.done(
        "clock",
        json!({"action": "advance", "by_ns": 5, "seat": first}),
    );
    let after = (now(&mut front, first), now(&mut front, second));
    assert_eq!(after, (before.0 + 5, before.1));
}

/// A seat's Yuna killed: its calls in flight fail with the cause, its programs end, its folders
/// go, its handle stays dead, and the other seat goes on.
#[test]
fn a_killed_yuna_fails_its_own_calls_alone() {
    let mut front = Front::start("killed");
    let (first, first_pid) = front.seat();
    let (second, second_pid) = front.seat();
    let program = front.sleeper(first);
    let lost = tree(first_pid);
    assert!(lost.contains(&program));
    let kept = front.sleeper(second);
    let waiting = front.send(
        "windows",
        json!({"seat": first, "app_id": "none", "wait_ms": 50_000}),
    );
    // In flight in its Yuna, once the next call is answered.
    front.done("outputs", json!({"action": "list", "seat": first}));
    signal(first_pid, Signal::KILL);
    let failed = failure(&front.result_of(waiting));
    assert!(
        failed.contains("seat 2 is dead") && failed.contains("was killed by SIGKILL"),
        "{failed}"
    );
    wait_until_gone(&lost);
    assert_eq!(front.refused("windows", json!({"seat": first})), failed);
    assert_eq!(
        front.refused("seat", json!({"action": "close", "seat": first})),
        failed
    );
    front.done("windows", json!({"seat": second}));
    assert!(runs(kept) && runs(second_pid));
    let (third, _) = front.seat();
    assert_eq!(third, 4);
    drop(front.input.take());
    assert!(front.wait().success(), "{}", front.log());
    assert_eq!(front.left(), Vec::<PathBuf>::new(), "{}", front.log());
}

/// A seat's Yuna stopped, as one stuck in a driver: the others answer meanwhile, `seat list`
/// says so, and `seat close` closes it, its programs ended.
#[test]
fn a_stopped_yuna_holds_no_other_back_and_closes() {
    let mut front = Front::start("stopped");
    let (first, first_pid) = front.seat();
    let (second, _) = front.seat();
    front.sleeper(first);
    let lost = tree(first_pid);
    signal(first_pid, Signal::STOP);
    let stuck = front.send("windows", json!({"seat": first}));
    front.done("windows", json!({"seat": second}));
    let list = front.done("seat", json!({"action": "list"}));
    assert_eq!(
        list["seats"][0],
        json!({"seat": first, "pid": first_pid, "answering": false})
    );
    assert_eq!(list["seats"][1]["seat"], json!(second), "{list}");
    let close = front.send("seat", json!({"action": "close", "seat": first}));
    // Both end with the kill, past the close's bound: in either order.
    let mut ends = [
        front.replies.recv_timeout(PATIENCE).expect("a reply"),
        front.replies.recv_timeout(PATIENCE).expect("a reply"),
    ];
    ends.sort_by_key(|reply| reply["id"].as_u64());
    assert_eq!(ends[0]["id"], json!(stuck));
    assert!(failure(&ends[0]["result"]).contains("seat 2 is closed"));
    assert_eq!(ends[1]["id"], json!(close));
    assert!(!runs(first_pid), "the reply comes once it is gone");
    let closed = tool_result::result_json(&ends[1]["result"]);
    assert_eq!(closed["closed"], json!(first), "{closed}");
    assert_eq!(closed["ended"], json!([first_pid]), "{closed}");
    wait_until_gone(&lost);
    front.done("windows", json!({"seat": second}));
}

/// A seat's Yuna that panics: its message fails the call that made it, and the seat stays dead.
#[cfg(debug_assertions)]
#[test]
fn a_panicked_yuna_tells_its_message() {
    let mut front = Front::start_with(
        "panicked",
        &[],
        &[(yuna::mcp::PANIC_ON_TOOL, "clock"), ("RUST_BACKTRACE", "0")],
    );
    let (first, first_pid) = front.seat();
    let (second, _) = front.seat();
    let lost = tree(first_pid);
    let failed = front.refused("clock", json!({"action": "now", "seat": first}));
    assert!(
        failed.contains("it panicked at ") && failed.contains("YUNA_PANIC_ON_TOOL asks"),
        "{failed}"
    );
    assert_eq!(front.refused("windows", json!({"seat": first})), failed);
    front.done("windows", json!({"seat": second}));
    wait_until_gone(&lost);
}

/// A front killed by SIGKILL, which runs nothing: every Yuna and program ends with it.
#[test]
fn a_killed_front_leaves_no_process() {
    let mut front = Front::start("front-killed");
    let seats = [front.seat(), front.seat(), front.seat()];
    for (seat, _) in seats {
        front.sleeper(seat);
    }
    // One that could end nothing itself.
    signal(seats[0].1, Signal::STOP);
    let all = tree(front.child.id());
    assert!(
        all.len() > 9,
        "three seats, their Yunas, inits and programs: {all:?}"
    );
    front.child.kill().expect("the front is killed");
    let _ = front.child.wait();
    wait_until_gone(&all);
    // What they left is swept by the next front, as it starts.
    assert!(!front.left().is_empty());
    let mut next = Command::new(env!("CARGO_BIN_EXE_yuna"))
        .arg("mcp")
        .env("XDG_RUNTIME_DIR", front.folder.join("runtime"))
        .env("TMPDIR", front.folder.join("tmp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the yuna binary runs");
    let until = Instant::now() + PATIENCE;
    while !front.left().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(next.stdin.take());
    assert!(next.wait().expect("its end").success());
    assert_eq!(front.left(), Vec::<PathBuf>::new());
}

/// SIGTERM has each Yuna end its programs and remove its folders; a stopped one is killed, and
/// what it leaves is swept.
#[test]
fn a_front_stopped_ends_every_yuna_in_order() {
    let mut front = Front::start("front-stopped");
    let (first, _) = front.seat();
    let (_, second_pid) = front.seat();
    front.sleeper(first);
    signal(second_pid, Signal::STOP);
    let mut under = tree(front.child.id());
    under.remove(&front.child.id());
    signal(front.child.id(), Signal::TERM);
    assert!(front.wait().success(), "{}", front.log());
    wait_until_gone(&under);
    assert_eq!(front.left(), Vec::<PathBuf>::new(), "{}", front.log());
}

/// A stuck Yuna that left a call unread, more than its socket takes, is killed all the same, by a
/// stop as by the input's end.
#[test]
fn a_front_stops_though_a_yuna_left_a_call_unread() {
    let mut fronts = [Front::start("unread-term"), Front::start("unread-end")];
    let mut yunas = BTreeSet::new();
    for front in &mut fronts {
        let (seat, pid) = front.seat();
        yunas.insert(pid);
        signal(pid, Signal::STOP);
        front.send(
            "clipboard",
            json!({"action": "set", "seat": seat, "text": "x".repeat(900_000)}),
        );
        // Taken by the front, once the next one is answered.
        let listed = front.send("seat", json!({"action": "list"}));
        front.result_of(listed);
    }
    signal(fronts[0].child.id(), Signal::TERM);
    drop(fronts[1].input.take());
    for front in &mut fronts {
        assert!(front.wait().success(), "{}", front.log());
        assert_eq!(front.left(), Vec::<PathBuf>::new(), "{}", front.log());
    }
    wait_until_gone(&yunas);
}

/// The longest line a client may send reaches its seat's Yuna or is refused, but never costs the
/// seat, though the front's number may be longer than the client's id.
#[test]
fn a_line_as_long_as_may_be_costs_no_seat() {
    let mut front = Front::start("long-line");
    let (seat, _) = front.seat();
    // The front's number for the next call has two digits, the client's id one.
    for _ in 0..10 {
        front.done("clock", json!({"action": "now", "seat": seat}));
    }
    for shorter in [0, 8, 100] {
        let line = |text: &str| {
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
                "name": "clipboard",
                "arguments": {"action": "set", "seat": seat, "text": text},
            }})
        };
        let fill = yuna::ipc::MAX_LINE - line("").to_string().len() - shorter;
        front.send_message(&line(&"x".repeat(fill)));
        front.result_of(1);
        front.done("clock", json!({"action": "now", "seat": seat}));
    }
}

/// Two Yunas killed one after the other, the second while what the first left is swept: nothing is
/// left of either, though no call comes.
#[test]
fn what_two_killed_yunas_left_is_swept() {
    let mut front = Front::start("swept");
    let ((first, first_pid), (_, second_pid)) = (front.seat(), front.seat());
    // A home whose sweep lasts longer than the second's death.
    let script = "i=0; while [ $i -lt 20000 ]; do : > \"$HOME/$i\"; i=$((i+1)); done";
    front.done(
        "spawn",
        json!({"action": "start", "seat": first, "command": ["sh", "-c", script]}),
    );
    let until = Instant::now() + PATIENCE;
    while front.done("spawn", json!({"action": "list", "seat": first}))["programs"][0]["state"]
        != json!("exited")
    {
        assert!(Instant::now() < until, "its files are not made");
        std::thread::sleep(Duration::from_millis(10));
    }
    for pid in [first_pid, second_pid] {
        signal(pid, Signal::KILL);
        std::thread::sleep(Duration::from_millis(20));
    }
    let until = Instant::now() + PATIENCE;
    while !front.left().is_empty() {
        assert!(Instant::now() < until, "left: {:?}", front.left());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// More requests at once than their replies may wait are all answered, by the front and by a
/// server alone, in a file, which wakes no one as it takes them: with the input closed behind
/// them, and with it left open.
#[test]
fn requests_past_the_replies_that_wait_are_all_answered() {
    /// Some 50 KiB a reply: 30 MiB, where 16 may wait.
    const REQUESTS: usize = 600;
    let mut requests = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params":
        {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "a-test"}}})
    .to_string();
    for id in 1..REQUESTS {
        // Short, so that one read takes them all.
        requests += &format!("\n{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/list\"}}");
    }
    requests.push('\n');
    for (name, options) in [("front", &[][..]), ("server", &["--seat-server"][..])] {
        for closed in [true, false] {
            let folder = fresh_folder(&format!("front-many-{name}-{closed}"));
            let replies = folder.join("replies");
            let mut command = Command::new(env!("CARGO_BIN_EXE_yuna"));
            command.arg("mcp").args(options);
            draw_with_test_renderer(&mut command);
            let mut child = command
                .env("XDG_RUNTIME_DIR", &folder)
                .env("TMPDIR", &folder)
                .stdin(Stdio::piped())
                .stdout(fs::File::create(&replies).expect("a file for the replies"))
                .stderr(Stdio::null())
                .spawn()
                .expect("the yuna binary runs");
            let mut input = child.stdin.take().expect("its input");
            input.write_all(requests.as_bytes()).expect("requests sent");
            let input = (!closed).then_some(input);
            let answered = || {
                let replies = fs::read(&replies).expect("the replies");
                replies.iter().filter(|&&byte| byte == b'\n').count()
            };
            let until = Instant::now() + PATIENCE;
            while answered() < REQUESTS
                && Instant::now() < until
                && child.try_wait().expect("its state").is_none()
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            let in_time = answered();
            drop(input);
            let status = child.wait().expect("its end");
            assert_eq!(in_time, REQUESTS, "{name}, input closed: {closed}");
            assert!(status.success());
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

/// A stop must not wait for a client that reads nothing, whose replies hold the Yunas back.
#[test]
fn a_front_whose_client_reads_nothing_stops() {
    let mut front = Front::start("unread");
    let (_, pid) = front.seat();
    let reading = Arc::clone(&front.reading);
    let held = reading.lock().expect("the reader never panics with it");
    // Each reply takes some 50 KiB: more than the 16 MiB past which the front reads no one.
    for id in 0..600 {
        front.send_message(&json!({
            "jsonrpc": "2.0", "id": format!("list-{id}"), "method": "tools/list",
            "params": {"_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            }}
        }));
    }
    let memory = |front: &Front| {
        fs::read_to_string(format!("/proc/{}/statm", front.child.id()))
            .ok()
            .and_then(|statm| statm.split(' ').nth(1)?.parse::<u64>().ok())
            .map_or(0, |pages| pages * 4096)
    };
    let until = Instant::now() + PATIENCE;
    while memory(&front) < 16 << 20 {
        assert!(Instant::now() < until, "its replies do not pile up");
        std::thread::sleep(Duration::from_millis(10));
    }
    signal(front.child.id(), Signal::TERM);
    assert!(front.wait().success(), "{}", front.log());
    assert!(!runs(pid), "its seat's Yuna");
    drop(held);
}

/// Requests sent at once, their input closed behind them, are answered in order before the front
/// ends: a script's use.
#[test]
fn requests_piped_whole_are_answered_before_the_end() {
    let mut front = Front::start("piped");
    let created = front.send("seat", json!({"action": "create"}));
    let listed = front.send("outputs", json!({"action": "list", "seat": 2}));
    let closed = front.send("seat", json!({"action": "close", "seat": 2}));
    drop(front.input.take());
    assert_eq!(front.result_of(created)["json"]["seat"], json!(2));
    assert_eq!(front.result_of(listed)["isError"], json!(false));
    assert_eq!(front.result_of(closed)["json"]["closed"], json!(2));
    assert!(front.wait().success(), "{}", front.log());
}

/// A Yuna that cannot start says why through the reply to `seat create`, which leaves no seat.
#[test]
fn a_yuna_that_cannot_start_is_told_why() {
    let mut front = Front::start_with("no-gpu", &["--gpu=/dev/null"], &[]);
    let refused = front.refused("seat", json!({"action": "create"}));
    // Each renderer says it its own way.
    let cause = match test_renderer() {
        RendererKind::Gles => "/dev/null",
        RendererKind::Vulkan => "no GPU",
    };
    assert!(
        refused.contains("could not start") && refused.contains(cause),
        "{refused}"
    );
    assert_eq!(
        front.done("seat", json!({"action": "list"})),
        json!({"seats": []})
    );
}
