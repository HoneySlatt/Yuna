//! `yuna mcp` as an agent's MCP client runs it: requests on its standard input, replies on its
//! standard output, nothing else there, and the programs it starts
//! ([ADR-0033](../../../docs/adr/0033-the-mcp-server.md),
//! [ADR-0078](../../../docs/adr/0078-agents-seats-in-one-yuna-frozen-until-stage-2s-core.md)).
//! The protocol's exchanges are tested in the test's own process (`tests/headless/mcp.rs`);
//! here, what needs a process of its own: the programs' environment, their logs, a whole tree of
//! processes ended when Yuna stops, and the accessibility trees of GTK 4 and Qt programs on their
//! seat's accessibility bus, which `yuna mcp` starts and serves as the AT-SPI registry, beside
//! the seat's session bus, on which it says that accessibility is on.

#![allow(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]

#[path = "common/application_environment.rs"]
mod application_environment;
#[path = "common/folders.rs"]
mod folders;
#[path = "common/namespaces.rs"]
mod namespaces;
#[path = "common/renderer.rs"]
mod renderer;
#[path = "common/tool_result.rs"]
mod tool_result;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use namespaces::{REQUIRE_NAMESPACES, unshare_works};

use application_environment::{application_environment, shell_variable};
use folders::fresh_folder;
use renderer::draw_with_test_renderer;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use yuna_bench::procfs::Proc;

/// The empty folder of test `name`'s `yuna mcp`: its runtime folder, its `TMPDIR` and its log.
fn test_folder(name: &str) -> PathBuf {
    fresh_folder(&format!("mcp-test-{name}"))
}

/// The longest a step may take: a debug build of Yuna starts llvmpipe, and CI's runners are slow.
const PATIENCE: Duration = Duration::from_secs(30);

/// The handle of the seat [`Yuna::start`] creates: the first agent's seat.
const SEAT: u64 = 2;

/// A `yuna mcp` process, and its folder: its runtime folder and its log.
struct Yuna {
    child: Child,
    input: Option<ChildStdin>,
    replies: mpsc::Receiver<Value>,
    folder: PathBuf,
    next_id: u64,
}

impl Yuna {
    /// Starts `yuna mcp`, with a `DISPLAY` and a session bus of its own environment that its
    /// programs must not see, and creates a seat, [`SEAT`].
    fn start(name: &str) -> Yuna {
        Yuna::start_in(test_folder(name))
    }

    /// Starts `yuna mcp` as [`Yuna::start`] does, in `folder`, a [`test_folder`] the test filled
    /// before the start: it is not emptied.
    fn start_in(folder: PathBuf) -> Yuna {
        let mut yuna = Yuna::launch_in(folder, None, &[], &[]);
        let created = yuna.call("seat", json!({"action": "create"}));
        assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
        yuna
    }

    /// Starts `yuna mcp` as [`Yuna::start`] does, its seats' programs contained as `mode` asks,
    /// in a folder named after `name` and `mode`.
    fn start_contained(name: &str, mode: Mode) -> Yuna {
        let folder = test_folder(&format!("{name}-{}", mode.name()));
        let mut yuna = Yuna::launch_in(folder, None, &mode.variables(), &[]);
        let created = yuna.call("seat", json!({"action": "create"}));
        assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
        yuna
    }

    /// Starts `yuna mcp` with no seat.
    fn start_without_seat(name: &str) -> Yuna {
        Yuna::start_with(name, None)
    }

    /// Starts `yuna mcp` with no seat, and at most `descriptors` open files when given.
    fn start_with(name: &str, descriptors: Option<u32>) -> Yuna {
        Yuna::launch(name, descriptors, &[])
    }

    /// Starts `yuna mcp` with no seat, at most `descriptors` open files when given, and
    /// `variables` added to its environment.
    fn launch(name: &str, descriptors: Option<u32>, variables: &[(&str, &str)]) -> Yuna {
        Yuna::launch_with_options(name, descriptors, variables, &[])
    }

    /// Starts `yuna mcp` as [`Yuna::launch`] does, with `options` after its own.
    fn launch_with_options(
        name: &str,
        descriptors: Option<u32>,
        variables: &[(&str, &str)],
        options: &[&str],
    ) -> Yuna {
        Yuna::launch_in(test_folder(name), descriptors, variables, options)
    }

    /// Starts `yuna mcp` as [`Yuna::launch`] does, with `options` after its own, in `folder`, a
    /// [`test_folder`] that is not emptied.
    fn launch_in(
        folder: PathBuf,
        descriptors: Option<u32>,
        variables: &[(&str, &str)],
        options: &[&str],
    ) -> Yuna {
        Yuna::launch_binary(
            std::path::Path::new(env!("CARGO_BIN_EXE_yuna")),
            folder,
            descriptors,
            variables,
            options,
        )
    }

    /// Starts the `yuna` at `yuna` as [`Yuna::launch_in`] does: `yuna mcp`, in a process group of
    /// its own, which a test may end as Codex ends an MCP server, by its group.
    fn launch_binary(
        yuna: &std::path::Path,
        folder: PathBuf,
        descriptors: Option<u32>,
        variables: &[(&str, &str)],
        options: &[&str],
    ) -> Yuna {
        let command = match descriptors {
            None => Command::new(yuna),
            Some(limit) => {
                let mut shell = Command::new(in_path("sh"));
                shell
                    .args(["-c", "ulimit -n \"$1\" && shift && exec \"$0\" \"$@\""])
                    .arg(yuna);
                shell.arg(limit.to_string());
                shell
            }
        };
        Yuna::run_command(command, folder, variables, options)
    }

    /// Starts `yuna mcp` with no seat, as [`Yuna::launch`] does, run by `wrapper`, a program and
    /// its arguments that execute Yuna in its own process: Yuna's pid is the wrapper's.
    fn launch_wrapped(name: &str, wrapper: &[std::ffi::OsString]) -> Yuna {
        let (program, arguments) = wrapper.split_first().expect("a wrapper");
        let mut command = Command::new(program);
        command.args(arguments).arg(env!("CARGO_BIN_EXE_yuna"));
        Yuna::run_command(command, test_folder(name), &[], &[])
    }

    /// Runs `command`, which executes `yuna`, as `yuna mcp`, in `folder`, with `variables` and
    /// `options`, as [`Yuna::launch_binary`] says.
    fn run_command(
        mut command: Command,
        folder: PathBuf,
        variables: &[(&str, &str)],
        options: &[&str],
    ) -> Yuna {
        for inner in ["runtime", "tmp"] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder.join(inner))
                .expect("a runtime folder and a temporary one");
        }
        // The server itself, without the front that `yuna mcp` is, which has its own tests
        // (`mcp_front.rs`): what a seat's Yuna runs (ADR-0222).
        command.args(["mcp", "--seat-server", "--output", "1920x1080@60,1"]);
        draw_with_test_renderer(&mut command);
        let mut child = command
            .args(options)
            .process_group(0)
            .env("XDG_RUNTIME_DIR", folder.join("runtime"))
            // The seats' homes go there (ADR-0105), removed with the test's folder.
            .env("TMPDIR", folder.join("tmp"))
            .env("YUNA_LOG", "info")
            .env("DISPLAY", ":99")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .envs(variables.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(folder.join("yuna.log")).expect("Yuna's log"))
            .spawn()
            .expect("the yuna binary runs");
        let stdout = child.stdout.take().expect("its standard output");
        let (sender, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                let reply: Value = serde_json::from_str(&line).unwrap_or_else(|_| {
                    panic!("standard output holds a line that is not MCP: {line:?}")
                });
                if sender.send(reply).is_err() {
                    return;
                }
            }
        });
        Yuna {
            input: child.stdin.take(),
            child,
            replies,
            folder,
            next_id: 1,
        }
    }

    fn runtime_dir(&self) -> PathBuf {
        self.folder.join("runtime")
    }

    /// Its `TMPDIR`, where its seats' homes go.
    fn temp_dir(&self) -> PathBuf {
        self.folder.join("tmp")
    }

    /// The folder of its seats' throwaway homes, in its `TMPDIR`
    /// ([ADR-0105](../../../docs/adr/0105-an-agents-programs-on-a-throwaway-home.md)), under
    /// the name it takes when that name is free.
    fn homes_folder(&self) -> PathBuf {
        self.temp_dir()
            .join(format!("yuna-mcp-homes-{}", self.child.id()))
    }

    /// The folder of its seats' sockets and its programs' logs and runtime folders, in its
    /// runtime folder.
    fn programs_folder(&self) -> PathBuf {
        self.runtime_dir()
            .join(format!("yuna-mcp-{}", self.child.id()))
    }

    /// Sends a call of a tool in 2026-07-28, without waiting for its reply; returns its id.
    fn send(&mut self, tool: &str, arguments: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
                "name": tool,
                "arguments": arguments,
            }
        });
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{request}").expect("the request is sent");
        id
    }

    /// Waits for it to exit by itself, its input left open; returns its status. Only a debug
    /// build's Yuna, which a panic can be asked of, exits so.
    #[cfg(debug_assertions)]
    fn wait_for_exit(&mut self) -> std::process::ExitStatus {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().expect("the process is waited for") {
                return status;
            }
            assert!(Instant::now() < until, "yuna did not stop\n{}", self.log());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Calls a tool in 2026-07-28 and returns its result, its JSON parsed under `json`.
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let id = self.send(tool, arguments);
        let reply = self.reply_to(id, tool);
        tool_result::with_json(reply["result"].clone())
    }

    /// Sends `message`, a JSON-RPC message the test writes whole, as one line.
    fn send_message(&mut self, message: &Value) {
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{message}").expect("the message is sent");
    }

    /// Waits for the reply to request `id`, `what`, for [`PATIENCE`] at most, and returns it;
    /// the replies to other requests that come meanwhile are dropped.
    fn reply_to(&mut self, id: u64, what: &str) -> Value {
        let until = Instant::now() + PATIENCE;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let reply = self
                .replies
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no reply to {what}\n{}", self.log()));
            if reply["id"] == json!(id) {
                return reply;
            }
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(self.folder.join("yuna.log")).unwrap_or_default()
    }

    /// Closes its input, as an MCP client stopping does, and waits for it to exit.
    fn close_and_wait(&mut self) -> std::process::ExitStatus {
        drop(self.input.take());
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().expect("the process is waited for") {
                return status;
            }
            assert!(Instant::now() < until, "yuna did not stop\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Yuna {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Waits until `ready` gives a value, or fails with `what`.
fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < until, "{what} never came");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The parent of process `pid`, from `/proc`; none once it has ended: gone, a zombie (`Z`), or
/// being reaped (`X`), which `/proc` shows for a moment, longer on a loaded machine.
fn parent_of(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    let mut fields = after_name.split_whitespace();
    let state = fields.next()?;
    if matches!(state, "Z" | "X") {
        return None;
    }
    fields.next()?.parse().ok()
}

/// A program started through `spawn` gets its seat's socket, its seat's X display and cookie,
/// never Yuna's own `DISPLAY` (ADR-0067), a runtime folder of its own, and no session bus
/// (`disabled:`, so that none is launched through X11); its
/// output goes to its log. A process its program
/// leaves behind is adopted by the program's guardian, a subreaper under Yuna
/// ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md));
/// `stop` signals a program; and when the client closes Yuna's input, every process under Yuna
/// is ended, one that ignores SIGTERM included, and the programs' folder removed. In both
/// containments: the pid a program prints is its namespace's in namespace mode, read here as
/// Yuna sees it.
#[test]
fn programs_get_a_clean_environment_and_their_whole_tree_ends_with_yuna() {
    for &mode in Mode::ALL {
        a_clean_environment_and_the_whole_tree_ending_with_yuna(mode);
    }
}

fn a_clean_environment_and_the_whole_tree_ending_with_yuna(mode: Mode) {
    let mut yuna = Yuna::start_contained("tree", mode);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "trap '' TERM; sleep 600 & echo grandchild=$!; env; wait"
        ]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let program = &started["json"]["program"];
    let shell = program["pid"].as_i64().expect("a pid") as i32;
    let yuna_pid = yuna.child.id() as i32;
    let root = seat_root(yuna_pid, shell);
    let guardian = guardian_of(root, shell);
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    assert!(log.starts_with(yuna.runtime_dir()), "{}", log.display());

    let output = wait_for("the program's output", || {
        let output = fs::read_to_string(&log).ok()?;
        output.contains("\nXDG_SESSION_TYPE=").then_some(output)
    });
    let variable = |name: &str| {
        output
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let display = variable("DISPLAY").expect("its seat's DISPLAY");
    assert_ne!(display, ":99", "Yuna's own DISPLAY reached a program");
    assert!(
        display
            .strip_prefix(':')
            .is_some_and(|n| n.parse::<u32>().is_ok()),
        "{display}"
    );
    let xauthority = PathBuf::from(variable("XAUTHORITY").expect("its seat's XAUTHORITY"));
    assert!(
        xauthority.starts_with(yuna.runtime_dir()),
        "{}",
        xauthority.display()
    );
    assert!(
        xauthority.ends_with("seat-2.x11/Xauthority"),
        "{}",
        xauthority.display()
    );
    // No session bus: none that a program would launch through X11 either.
    assert_eq!(
        variable("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        Some("disabled:")
    );
    assert_eq!(variable("YUNA_SEAT").as_deref(), Some("2"));
    let socket = PathBuf::from(variable("WAYLAND_DISPLAY").expect("WAYLAND_DISPLAY"));
    assert!(socket.is_absolute() && socket.starts_with(yuna.runtime_dir()));
    assert!(socket.ends_with("seat-2"), "{}", socket.display());
    assert!(
        fs::metadata(&socket)
            .expect("the socket")
            .file_type()
            .is_socket()
    );
    let runtime = PathBuf::from(variable("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR"));
    assert!(runtime.starts_with(yuna.runtime_dir()) && runtime != yuna.runtime_dir());
    assert_eq!(
        fs::read_dir(&runtime).expect("its runtime folder").count(),
        0
    );
    let grandchild: i32 = variable("grandchild")
        .and_then(|pid| pid.parse().ok())
        .expect("the grandchild's pid");
    let grandchild = as_yuna_sees(root, grandchild);

    // The shell killed, its child is its guardian's.
    kill_process(Pid::from_raw(shell).expect("a pid"), Signal::KILL).expect("SIGKILL is sent");
    let ended = wait_for("the shell's end", || {
        let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
        let program = listed["json"]["programs"][0].clone();
        (program["state"] == json!("killed")).then_some(program)
    });
    assert_eq!(ended["signal"], json!(9));
    assert_eq!(parent_of(grandchild), Some(guardian));

    // A start that fails leaves the next one free to start.
    let missing = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["no-such-program-x"]}),
    );
    assert_eq!(missing["isError"], json!(true));
    let second = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(second["isError"], json!(false), "{second}");
    let second_id = second["json"]["program"]["id"].clone();
    let stopped = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": second_id}),
    );
    assert_eq!(stopped["json"]["signal"], json!("SIGTERM"));
    wait_for("the second program's end", || {
        let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
        let program = listed["json"]["programs"][1].clone();
        (program["signal"] == json!(15)).then_some(())
    });
    let again = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": second_id}),
    );
    assert_eq!(again["isError"], json!(true));

    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    wait_for("the grandchild's end", || {
        parent_of(grandchild).is_none().then_some(())
    });
    let left: Vec<_> = fs::read_dir(yuna.runtime_dir())
        .expect("the runtime folder")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(left, Vec::<std::ffi::OsString>::new(), "{}", yuna.log());
}

/// A program found in the test's own `PATH`, by its full path.
fn in_path(program: &str) -> PathBuf {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|folder| folder.join(program))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{program} is not in PATH"))
}

/// An agent starts Alacritty through `spawn`, with the tests' pinned environment, finds its
/// window through `windows`, waiting for it, clicks it and types a command into its shell, which
/// runs it: the path of M1.5's story, through MCP alone.
#[test]
fn an_agent_starts_alacritty_finds_its_window_and_types_into_it() {
    let mut yuna = Yuna::start("alacritty");
    let env: BTreeMap<&str, String> = application_environment(&yuna.folder.join("home"))
        .into_iter()
        .map(|(name, value)| (name, value.to_string_lossy().into_owned()))
        .collect();
    let shell = in_path("sh");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "env": env, "command": [
            "alacritty", "--option", "cursor.style.blinking=\"Never\"", "--command", shell
        ]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    let found = yuna.call(
        "windows",
        json!({"seat": SEAT, "app_id": "Alacritty", "wait_ms": 50_000}),
    );
    let windows = &found["json"]["windows"];
    let log = started["json"]["program"]["log"]
        .as_str()
        .map(|log| fs::read_to_string(log).unwrap_or_default())
        .unwrap_or_default();
    assert_eq!(windows[0]["app_id"], json!("Alacritty"), "{found}\n{log}");
    assert_eq!(windows[0]["output"], json!(1));
    assert_eq!(
        windows[0]["rect"],
        // A new column is half the output: (1920 − 3 × 16) / 2 wide, 1080 − 2 × 16 tall.
        json!({"x": 16.0, "y": 16.0, "width": 936.0, "height": 1048.0})
    );
    assert!(windows[0]["pid"].is_i64());

    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": SEAT, "x": 400, "y": 300}),
    );
    assert_eq!(
        clicked["json"]["pointer"]["window"], windows[0]["id"],
        "{clicked}"
    );
    let typed_file = yuna.folder.join("typed");
    let command = format!("touch {}\n", typed_file.display());
    let typed = yuna.call(
        "keyboard",
        json!({"action": "type", "seat": SEAT, "text": command}),
    );
    assert_eq!(
        typed["json"]["keyboard_window"], windows[0]["id"],
        "{typed}"
    );
    wait_for("the command typed into Alacritty's shell", || {
        typed_file.exists().then_some(())
    });
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The state of program `index`, as `spawn list` gives it.
fn program(yuna: &mut Yuna, index: usize) -> Value {
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    listed["json"]["programs"][index].clone()
}

/// A program inherits no descriptor of Yuna's beyond its standard input, output and errors; its
/// log keeps its first `LOG_HEAD` and newest `LOG_TAIL` bytes and counts the rest; a program
/// whose first process left while one it started runs is still stopped, its whole group with it.
#[test]
fn a_program_gets_no_descriptor_of_yunas_a_bounded_log_and_a_group_that_stops() {
    let mut yuna = Yuna::start("bounds");
    // `; true` keeps the shell from becoming `ls`: the folder listed is the shell's.
    let listed = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", "ls /proc/$$/fd; true"]}),
    );
    let log = PathBuf::from(listed["json"]["program"]["log"].as_str().expect("a log"));
    wait_for("the first program's end", || {
        (program(&mut yuna, 0)["state"] == json!("exited")).then_some(())
    });
    let descriptors = fs::read_to_string(&log).expect("its log");
    assert_eq!(descriptors, "0\n1\n2\n");

    let over = 1 << 17;
    let kept = yuna::mcp::LOG_HEAD + yuna::mcp::LOG_TAIL;
    let flood = format!("head -c {} /dev/zero", kept + over);
    yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", flood]}),
    );
    let flooded = wait_for("the flood's last bytes", || {
        let flooded = program(&mut yuna, 1);
        (flooded["state"] == json!("exited") && flooded["log_dropped"] == json!(over))
            .then_some(flooded)
    });
    assert_eq!(flooded["log_bytes"], json!(kept));

    yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", "sleep 600 & exit 0"]}),
    );
    let left = wait_for("the wrapper's end", || {
        let left = program(&mut yuna, 2);
        (left["state"] == json!("exited")).then_some(left)
    });
    assert_eq!(left["group_running"], json!(true));
    let stopped = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": 3}),
    );
    assert_eq!(stopped["isError"], json!(false), "{stopped}");
    wait_for("the group's end", || {
        (program(&mut yuna, 2)["group_running"] == json!(false)).then_some(())
    });
    let again = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": 3}),
    );
    assert_eq!(again["isError"], json!(true));

    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// At most 64 programs run at once; 128 are remembered, the oldest that ended forgotten with
/// its log.
#[test]
fn programs_running_and_remembered_are_bounded() {
    let mut yuna = Yuna::start("many");
    let mut first_log = None;
    for _ in 0..64 {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
        );
        assert_eq!(started["isError"], json!(false), "{started}");
        first_log.get_or_insert_with(|| {
            PathBuf::from(started["json"]["program"]["log"].as_str().expect("a log"))
        });
    }
    let refused = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(refused["isError"], json!(true));
    yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": 1}),
    );
    wait_for("the first program's end", || {
        (program(&mut yuna, 0)["state"] == json!("killed")).then_some(())
    });
    let first_log = first_log.expect("the first log");
    assert!(first_log.exists());
    // 63 run; 65 more that end at once make 129 remembered, past the 128 kept.
    for _ in 0..65 {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["true"]}),
        );
        assert_eq!(started["isError"], json!(false), "{started}");
        wait_for("a program's end", || {
            let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
            let programs = listed["json"]["programs"].as_array()?.clone();
            let running = programs.iter().filter(|p| p["state"] == json!("running"));
            (running.count() == 63).then_some(())
        });
    }
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    let programs = listed["json"]["programs"].as_array().expect("a list");
    assert_eq!(programs.len(), 128);
    assert_eq!(programs[0]["id"], json!(2));
    assert!(!first_log.exists());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A run that failed, or was killed, keeps its folder; a process id that comes round again gives
/// the next run its name. The next `yuna mcp` must not start on what it left.
#[test]
fn a_folder_a_failed_run_kept_is_emptied_before_yuna_starts() {
    let kept = test_folder("kept");
    let left = kept.join("left-by-a-failed-run");
    fs::write(&left, "").expect("a file of the failed run");
    let mut yuna = Yuna::start("kept");
    assert!(
        !left.exists(),
        "the folder a failed run kept is used as it was"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// `yuna mcp` refuses a standard input that is not a pipe or a socket, rather than spinning on a
/// file it cannot watch.
#[test]
fn a_file_as_input_is_refused() {
    let folder = fresh_folder("mcp-file");
    let requests = folder.join("requests");
    fs::write(&requests, "{}\n").expect("a file of requests");
    let output = Command::new(env!("CARGO_BIN_EXE_yuna"))
        .args(["mcp", "--seat-server", "--output", "640x480@60,1"])
        .env("XDG_RUNTIME_DIR", &folder)
        .stdin(fs::File::open(&requests).expect("the file"))
        .output()
        .expect("the yuna binary runs");
    let left = fs::read_dir(&folder)
        .map(|entries| entries.count())
        .unwrap_or(0);
    let _ = fs::remove_dir_all(&folder);
    // The request file alone: no socket, no programs' folder left.
    assert_eq!(left, 1);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not a file"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The logs of a seat's programs keep to their share: once whole logs fill it, the oldest program
/// that ended with a long log is forgotten, one with a short log never; and while none can be, a
/// new program's log keeps 64 KiB of each end.
#[test]
fn the_programs_logs_keep_to_their_share() {
    use yuna::mcp::{LOG_HEAD, LOG_TAIL, LOGS_SHARE};
    let mut yuna = Yuna::start("logs-share");
    let whole = LOG_HEAD + LOG_TAIL;
    let start = |yuna: &mut Yuna, script: &str| {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", script]}),
        );
        started["json"]["program"]["id"].as_u64().expect("an id")
    };
    let list = |yuna: &mut Yuna| {
        let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
        listed["json"]["programs"]
            .as_array()
            .cloned()
            .expect("a list")
    };
    let write = format!("head -c {} /dev/zero", whole + 1);
    let settled = |yuna: &mut Yuna, count: usize, state: &str| {
        wait_for("the programs' output", || {
            let programs = list(yuna);
            let written = |program: &Value| {
                let bytes = |key: &str| program[key].as_u64().unwrap_or(0);
                program["state"] == json!(state)
                    && bytes("log_bytes") + bytes("log_dropped") > whole
            };
            (programs.iter().filter(|program| written(program)).count() >= count)
                .then_some(programs)
        })
    };
    let short = start(&mut yuna, "echo short");
    let fits = usize::try_from(LOGS_SHARE / whole).expect("a count") - 1;
    let ended = fill_the_logs_share(&mut yuna, "");
    // Two of them make room for each two that stay.
    let running: Vec<u64> = (0..fits + 2)
        .map(|_| start(&mut yuna, &format!("{write}; exec sleep 600")))
        .collect();
    let programs = settled(&mut yuna, fits + 2, "running");
    let ids: Vec<u64> = programs.iter().filter_map(|p| p["id"].as_u64()).collect();
    assert!(ids.contains(&short), "{ids:?}");
    assert!(!ended.iter().any(|id| ids.contains(id)), "{ids:?}");
    let kept: Vec<u64> = programs
        .iter()
        .filter(|program| running.contains(&program["id"].as_u64().unwrap_or(0)))
        .filter_map(|program| program["log_bytes"].as_u64())
        .collect();
    let small = kept.iter().filter(|&&bytes| bytes == 128 << 10).count();
    assert!((1..=2).contains(&small), "{kept:?}");
    assert_eq!(
        kept.iter().filter(|&&bytes| bytes == whole).count(),
        fits + 2 - small
    );
    assert!(kept.iter().sum::<u64>() <= LOGS_SHARE + (small as u64) * (128 << 10));
}

/// Starts programs until whole logs fill the logs' share, each with `then` behind its output; gives
/// their ids once all is written.
fn fill_the_logs_share(yuna: &mut Yuna, then: &str) -> Vec<u64> {
    use yuna::mcp::{LOG_HEAD, LOG_TAIL, LOGS_SHARE};
    let whole = LOG_HEAD + LOG_TAIL;
    // Not one byte more: Yuna then reads slowly, and sees the output's end only later.
    let written = whole - 1;
    let script = format!("head -c {written} /dev/zero{then}");
    let ids: Vec<u64> = (0..LOGS_SHARE / whole)
        .map(|_| {
            program_id(&yuna.call(
                "spawn",
                json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", script]}),
            ))
        })
        .collect();
    let state = if then.is_empty() { "exited" } else { "running" };
    wait_for("the programs' output", || {
        let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
        let programs = listed["json"]["programs"].as_array()?.clone();
        ids.iter()
            .all(|&id| {
                programs.iter().any(|program| {
                    program["id"] == json!(id)
                        && program["state"] == json!(state)
                        && program["log_bytes"] == json!(written)
                })
            })
            .then_some(())
    });
    ids
}

/// The ids of the programs remembered.
fn programs_remembered(yuna: &mut Yuna) -> Vec<u64> {
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    let programs = listed["json"]["programs"].as_array().expect("a list");
    programs.iter().filter_map(|p| p["id"].as_u64()).collect()
}

/// A start that fails costs no ended program its log and its exit code, though a start that
/// succeeds would have.
#[test]
fn a_start_that_fails_forgets_no_program() {
    let mut yuna = Yuna::start("logs-failed-start");
    let ended = fill_the_logs_share(&mut yuna, "");
    let failed = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["/nonexistent/program"]}),
    );
    assert_eq!(failed["isError"], json!(true), "{failed}");
    assert_eq!(programs_remembered(&mut yuna), ended);
    let started = program_id(&yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["true"]}),
    ));
    let remembered = programs_remembered(&mut yuna);
    assert!(remembered.contains(&started), "{remembered:?}");
    let forgotten = ended.iter().filter(|id| !remembered.contains(id)).count();
    assert_eq!(forgotten, 1, "{remembered:?}");
}

/// An ended program whose log leaves too little room for a whole one is not forgotten for it.
#[test]
fn a_log_that_makes_no_room_is_not_forgotten() {
    let mut yuna = Yuna::start("logs-no-room");
    let ended = program_id(&yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["head", "-c", "200000", "/dev/zero"]}),
    ));
    wait_for("the first program's end", || {
        let first = program(&mut yuna, 0);
        (first["state"] == json!("exited") && first["log_bytes"] == json!(200_000)).then_some(())
    });
    let running = fill_the_logs_share(&mut yuna, "; exec sleep 600");
    let small = program_id(&yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["true"]}),
    ));
    let expected: Vec<u64> = [ended].into_iter().chain(running).chain([small]).collect();
    assert_eq!(programs_remembered(&mut yuna), expected);
}

/// A program forgotten while a tree it left still writes keeps no place on the disk: no call can
/// read its log any more.
#[test]
fn a_forgotten_programs_log_is_emptied_and_takes_nothing_more() {
    let mut yuna = Yuna::start("logs-forgotten");
    let script = "(while :; do head -c 100000 /dev/zero; sleep 0.05; done) & exit 0";
    let first = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", script]}),
    );
    let forgotten = program_id(&first);
    let log = first["json"]["program"]["log"]
        .as_str()
        .expect("a log")
        .to_owned();
    while programs_remembered(&mut yuna).contains(&forgotten) {
        // Refused while the trees of those before have not all ended.
        yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["true"]}),
        );
    }
    let held = fs::read_dir(format!("/proc/{}/fd", yuna.child.id()))
        .expect("Yuna's descriptors")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|fd| {
            fs::read_link(fd)
                .is_ok_and(|target| target.to_string_lossy() == format!("{log} (deleted)"))
        })
        .expect("the log is read on, so that the tree it left is not held back");
    for _ in 0..5 {
        assert_eq!(fs::metadata(&held).expect("the log").len(), 0);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether process `pid` lives: neither gone nor a zombie.
fn alive(pid: i32) -> bool {
    parent_of(pid).is_some()
}

/// A number the program `log` printed as `name=<number>`, once it did.
fn printed(log: &std::path::Path, name: &str) -> i32 {
    wait_for(name, || {
        fs::read_to_string(log).ok()?.lines().find_map(|line| {
            line.strip_prefix(&format!("{name}="))
                .and_then(|pid| pid.parse().ok())
        })
    })
}

/// Closing a seat ([ADR-0095](../../../docs/adr/0095-an-agents-seat-through-mcp-its-tools-input-keyboard-layouts-and-closing.md)) ends its
/// processes and those alone, and answers once they are gone: its program, which ignores
/// SIGTERM and gets SIGKILL 2 s later, and a daemon that left its parents and its group, which
/// its program's guardian adopted. A daemon that also empties its environment is ended too: it
/// never left its seat's init
/// ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
/// Another seat's programs run on, and `spawn stop` refuses another seat's program. A program
/// of that seat that asks to join the closed seat's program's process group is refused, each
/// program in its guardian's own session: it stays its own seat's, runs on when the other
/// closes, and ends when its own does. The seat's socket goes. In both containments, the pids
/// the programs print read as Yuna sees them.
#[test]
fn closing_a_seat_ends_its_processes_and_no_other_seats() {
    for &mode in Mode::ALL {
        closing_a_seat_ends_its_processes_and_no_other_seats_in(mode);
    }
}

fn closing_a_seat_ends_its_processes_and_no_other_seats_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("close", mode);
    let other = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(other["json"]["seat"], json!(3), "{other}");
    let socket_2 = PathBuf::from(
        yuna.call("seat", json!({"action": "list"}))["json"]["seats"][0]["socket"]
            .as_str()
            .expect("a socket")
            .to_owned(),
    );
    assert!(
        fs::metadata(&socket_2)
            .expect("its socket")
            .file_type()
            .is_socket()
    );

    // A daemon of its own session, its parent gone: its program's guardian, subreaper, adopts
    // it.
    let script = yuna.folder.join("daemons.sh");
    fs::write(
        &script,
        "trap '' TERM\n\
         (setsid sh -c 'echo daemon=$$; exec sleep 600' &)\n\
         S=$(command -v sleep)\n\
         (env -i \"$(command -v setsid)\" \"$(command -v sh)\" -c \"echo escaped=\\$\\$; exec $S 600\" &)\n\
         echo shell=$$\n\
         while true; do sleep 1; done\n",
    )
    .expect("the script");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", script]}),
    );
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let log = PathBuf::from(
        started["json"]["program"]["log"]
            .as_str()
            .unwrap_or_else(|| panic!("{started}")),
    );
    let program = started["json"]["program"]["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    let yuna_pid = yuna.child.id() as i32;
    let root = seat_root(yuna_pid, program);
    let guardian = guardian_of(root, program);
    let shell = as_yuna_sees(root, printed(&log, "shell"));
    assert_eq!(shell, program, "the shell is the program's own process");
    let daemon = as_yuna_sees(root, printed(&log, "daemon"));
    let escaped = as_yuna_sees(root, printed(&log, "escaped"));
    wait_for("the daemons' adoption by the program's guardian", || {
        (parent_of(daemon) == Some(guardian) && parent_of(escaped) == Some(guardian)).then_some(())
    });
    let neighbour = yuna.call(
        "spawn",
        json!({"action": "start", "seat": 3, "command": ["sleep", "600"]}),
    );
    let neighbour_id = neighbour["json"]["program"]["id"].clone();
    let neighbour = neighbour["json"]["program"]["pid"].as_i64().expect("a pid") as i32;
    let not_ours = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": neighbour_id}),
    );
    assert_eq!(not_ours["isError"], json!(true), "another seat's program");
    // A process of seat 3 asks to join the process group seat 2's program leads, by its pid as
    // Yuna sees it: refused, as each program runs in its guardian's own session, and the group
    // is not even in seat 3's PID namespace in namespace mode.
    let joiner = yuna.call(
        "spawn",
        json!({"action": "start", "seat": 3, "command": ["python3", "-c", format!(
            "import os, time\ntry:\n    os.setpgid(0, {shell})\n    print('joined=%d' % os.getpid(), flush=True)\nexcept OSError:\n    print('refused=%d' % os.getpid(), flush=True)\ntime.sleep(600)"
        )]}),
    );
    let joiner_pid = joiner["json"]["program"]["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{joiner}")) as i32;
    let joiner_log = PathBuf::from(
        joiner["json"]["program"]["log"]
            .as_str()
            .unwrap_or_else(|| panic!("{joiner}")),
    );
    let (answer, printed_pid) = wait_for("the joiner's answer", || {
        fs::read_to_string(&joiner_log)
            .ok()?
            .lines()
            .find_map(|line| {
                let (answer, pid) = line.split_once('=')?;
                Some((answer.to_owned(), pid.parse::<i32>().ok()?))
            })
    });
    assert_eq!(
        answer, "refused",
        "a process of seat 3 joined seat 2's group"
    );
    let joiner_root = seat_root(yuna_pid, joiner_pid);
    assert_ne!(joiner_root, root, "seat 3's init is its own");
    let joiner = as_yuna_sees(joiner_root, printed_pid);
    assert_eq!(
        joiner, joiner_pid,
        "the joiner is its program's own process"
    );

    let began = Instant::now();
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    let took = began.elapsed();
    let result = &closed["json"];
    assert_eq!(result["closed"], json!(SEAT), "{closed}");
    let ended: Vec<i64> = result["ended"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    assert!(
        ended.contains(&i64::from(shell)) && ended.contains(&i64::from(daemon)),
        "{result}"
    );
    assert!(ended.contains(&i64::from(escaped)) && !ended.contains(&i64::from(neighbour)));
    assert_eq!(result["left_running"], json!([]));
    // The shell ignores SIGTERM: SIGKILL 2 s later, and the answer soon after.
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(4),
        "{took:?}"
    );
    assert!(!alive(shell) && !alive(daemon) && !alive(escaped));
    assert!(alive(neighbour) && alive(joiner));
    assert!(!ended.contains(&i64::from(joiner)), "{result}");
    assert!(!socket_2.exists(), "its socket is removed");
    let gone = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    assert_eq!(gone["isError"], json!(true));
    let seats = yuna.call("seat", json!({"action": "list"}));
    assert_eq!(seats["json"]["seats"][0]["seat"], json!(3));

    // Seat 3 closed in turn ends the joiner with it.
    let closed = yuna.call("seat", json!({"action": "close", "seat": 3}));
    let ended = &closed["json"]["ended"];
    assert!(
        ended.as_array().is_some_and(|ended| {
            ended.contains(&json!(joiner)) && ended.contains(&json!(neighbour))
        }),
        "{closed}"
    );
    assert!(!alive(joiner) && !alive(neighbour), "{closed}");

    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Whether a Wayland server answers on `stream`: a `wl_display.sync` written by hand, object 1,
/// opcode 0, a message of 12 bytes creating object 2, gets `wl_callback.done` back.
fn answers_wayland(stream: &mut std::os::unix::net::UnixStream) -> bool {
    use std::io::Read;
    let mut request = Vec::new();
    for word in [1_u32, 12 << 16, 2] {
        request.extend_from_slice(&word.to_ne_bytes());
    }
    stream
        .set_read_timeout(Some(PATIENCE))
        .expect("a read timeout");
    let mut reply = [0; 64];
    stream.write_all(&request).is_ok() && matches!(stream.read(&mut reply), Ok(1..))
}

/// A seat's programs that open connections until Yuna runs out of descriptors never stop Yuna
/// (ADR-0080): its seat's socket rests, Yuna keeps answering, and once they close, a new client
/// connects again.
#[test]
fn running_out_of_descriptors_pauses_a_seats_socket_and_stops_nothing() {
    let mut yuna = Yuna::start_with("descriptors", Some(96));
    let created = yuna.call("seat", json!({"action": "create"}));
    let socket = PathBuf::from(
        created["json"]["socket"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}")),
    );
    let flood: Vec<std::os::unix::net::UnixStream> = (0..150)
        .filter_map(|_| std::os::unix::net::UnixStream::connect(&socket).ok())
        .collect();
    assert!(flood.len() > 96, "the kernel's backlog holds the rest");
    wait_for("the socket's pause", || {
        yuna.log().contains("a seat's socket pauses").then_some(())
    });
    let listed = yuna.call("seat", json!({"action": "list"}));
    assert_eq!(listed["json"]["seats"][0]["seat"], json!(SEAT));
    drop(flood);
    let mut client = wait_for("a new connection", || {
        std::os::unix::net::UnixStream::connect(&socket).ok()
    });
    assert!(answers_wayland(&mut client), "{}", yuna.log());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The variables that make a debug build's Yuna panic on `clock`'s call
/// ([`yuna::mcp::PANIC_ON_TOOL`]), with no backtrace, which a debug build takes a while to write:
/// the time measured is the fatal path's alone.
#[cfg(debug_assertions)]
const PANIC_ON_CLOCK: &[(&str, &str)] =
    &[(yuna::mcp::PANIC_ON_TOOL, "clock"), ("RUST_BACKTRACE", "0")];

/// Whether Yuna's errors hold the panic `clock`'s call asked for, as the standard hook writes it.
#[cfg(debug_assertions)]
fn holds_the_panic(log: &str) -> bool {
    log.contains("panicked at")
        && log.contains("asks Yuna's state thread to panic when `clock` is called")
}

/// A panic of Yuna's state thread stops it at once, with status 101
/// ([ADR-0080](../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)): every
/// process under it ends first, a program whose whole tree ignores SIGTERM included, an orphan
/// its program's guardian adopted with it, SIGKILL coming `END_GRACE` after SIGTERM; its folder
/// in `XDG_RUNTIME_DIR` goes; and its errors hold the panic's message. The panic is asked through
/// `YUNA_PANIC_ON_TOOL`, which a debug build alone has. In both containments, the pids the
/// program prints read as Yuna sees them.
#[cfg(debug_assertions)]
#[test]
fn a_panic_of_the_state_ends_every_program_and_removes_the_folder() {
    for &mode in Mode::ALL {
        a_panic_of_the_state_ends_every_program_and_removes_the_folder_in(mode);
    }
}

#[cfg(debug_assertions)]
fn a_panic_of_the_state_ends_every_program_and_removes_the_folder_in(mode: Mode) {
    use yuna::mcp::{END_GRACE, KILL_WAIT};
    let mut variables = PANIC_ON_CLOCK.to_vec();
    variables.extend(mode.variables());
    let mut yuna = Yuna::launch(&format!("panic-{}", mode.name()), None, &variables);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c",
            "trap '' TERM; sleep 600 & echo child=$!; (sleep 600 & echo orphan=$!); \
             echo shell=$$; wait"
        ]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let log = PathBuf::from(started["json"]["program"]["log"].as_str().expect("a log"));
    let program = started["json"]["program"]["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    let yuna_pid = yuna.child.id() as i32;
    let root = seat_root(yuna_pid, program);
    let guardian = guardian_of(root, program);
    let tree = [
        as_yuna_sees(root, printed(&log, "shell")),
        as_yuna_sees(root, printed(&log, "child")),
        as_yuna_sees(root, printed(&log, "orphan")),
    ];
    assert_eq!(tree[0], program, "the shell is the program's own process");
    wait_for("the orphan's adoption by the program's guardian", || {
        (parent_of(tree[2]) == Some(guardian)).then_some(())
    });
    let folder = yuna.runtime_dir().join(format!("yuna-mcp-{yuna_pid}"));
    assert!(folder.is_dir(), "{}", folder.display());

    let began = Instant::now();
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    let took = began.elapsed();
    eprintln!("Yuna stopped {} ms after the call", took.as_millis());
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    // The tree ignores SIGTERM: it ends at SIGKILL, END_GRACE later, and is reaped at once.
    assert!(
        took >= END_GRACE && took < END_GRACE + KILL_WAIT + Duration::from_secs(1),
        "{took:?}"
    );
    for pid in tree {
        assert!(!alive(pid), "process {pid} outlived Yuna");
    }
    assert!(!folder.exists(), "{} is left", folder.display());
    assert!(holds_the_panic(&yuna.log()), "{}", yuna.log());
}

/// A panic with no program running stops Yuna at once, with nothing to wait for; its folder,
/// which holds a seat's socket, goes.
#[cfg(debug_assertions)]
#[test]
fn a_panic_with_no_program_stops_yuna_at_once() {
    use yuna::mcp::END_GRACE;
    let mut yuna = Yuna::launch("panic-alone", None, PANIC_ON_CLOCK);
    let created = yuna.call("seat", json!({"action": "create"}));
    let socket = PathBuf::from(
        created["json"]["socket"]
            .as_str()
            .unwrap_or_else(|| panic!("{created}")),
    );
    let folder = yuna
        .runtime_dir()
        .join(format!("yuna-mcp-{}", yuna.child.id()));
    assert!(socket.starts_with(&folder), "{}", socket.display());

    let began = Instant::now();
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    let took = began.elapsed();
    eprintln!("Yuna stopped {} ms after the call", took.as_millis());
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    assert!(took < END_GRACE / 2, "{took:?}");
    assert!(!folder.exists(), "{} is left", folder.display());
    assert!(holds_the_panic(&yuna.log()), "{}", yuna.log());
}

/// `events`' answer to `arguments`, which must not fail.
fn events(yuna: &mut Yuna, arguments: Value) -> Value {
    let result = yuna.call("events", arguments);
    assert_eq!(result["isError"], json!(false), "{result}");
    result["json"].clone()
}

/// The id of the program a `spawn start` started.
fn program_id(started: &Value) -> u64 {
    started["json"]["program"]["id"]
        .as_u64()
        .unwrap_or_else(|| panic!("{started}"))
}

/// A Wayland client written by hand, in Python's standard library alone: it binds
/// `wl_compositor` and `wl_subcompositor`, makes two surfaces, and makes the first a subsurface
/// of the second twice, a role it already has, then reads until the connection closes.
const ROLE_TWICE: &str = r#"
import os, socket, struct, sys

def message(target, opcode, payload=b""):
    return struct.pack("=II", target, (8 + len(payload)) << 16 | opcode) + payload

def string(text):
    data = text.encode() + b"\0"
    return struct.pack("=I", len(data)) + data + b"\0" * (-len(data) % 4)

wayland = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
wayland.connect(os.environ["WAYLAND_DISPLAY"])
# wl_display.get_registry, object 2, then wl_display.sync, object 3.
wayland.sendall(message(1, 1, struct.pack("=I", 2)) + message(1, 0, struct.pack("=I", 3)))
names, data, synced = {}, b"", False
while not synced:
    chunk = wayland.recv(65536)
    if not chunk:
        sys.exit("the connection closed before the globals came")
    data += chunk
    while len(data) >= 8:
        target, word = struct.unpack("=II", data[:8])
        size = word >> 16
        if len(data) < size:
            break
        body, data = data[8:size], data[size:]
        if target == 2 and word & 0xFFFF == 0:
            name, length = struct.unpack("=II", body[:8])
            names[body[8:8 + length - 1].decode()] = name
        synced = synced or target == 3

def bind(interface, version, new_id):
    return message(2, 0, struct.pack("=I", names[interface]) + string(interface)
                   + struct.pack("=II", version, new_id))

requests = bind("wl_compositor", 4, 4) + bind("wl_subcompositor", 1, 5)
requests += message(4, 0, struct.pack("=I", 6)) + message(4, 0, struct.pack("=I", 7))
requests += message(5, 1, struct.pack("=III", 8, 6, 7)) + message(5, 1, struct.pack("=III", 9, 6, 7))
wayland.sendall(requests)
while wayland.recv(65536):
    pass
print("closed", flush=True)
"#;

/// A program whose Wayland client breaks the protocol is told, through `events`, as
/// `client_left` with the error Yuna sent, its pid and its program's id, waited for; `spawn list`
/// then gives the program that error, and `events` its exit.
#[test]
fn a_programs_protocol_error_is_told_and_kept_on_the_program() {
    let mut yuna = Yuna::start("protocol-error");
    let script = yuna.folder.join("role_twice.py");
    fs::write(&script, ROLE_TWICE).expect("the client's script");
    let start = events(&mut yuna, json!({"seat": SEAT}))["next"].clone();
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["python3", "-I", script]}),
    );
    let id = program_id(&started);
    let pid = started["json"]["program"]["pid"].clone();
    let told = events(
        &mut yuna,
        json!({"seat": SEAT, "after": start, "kinds": ["client_left"], "wait_ms": 20_000}),
    );
    let left = &told["events"][0];
    assert_eq!(left["reason"], json!("protocol_error"), "{told}");
    assert_eq!(left["program"], json!(id), "{told}");
    assert_eq!(left["pid"], pid, "{told}");
    let error = left["error"].clone();
    assert_eq!(error["interface"], json!("wl_subcompositor"), "{told}");
    assert_eq!(error["object"], json!(5));
    // `wl_subcompositor.error.bad_surface`.
    assert_eq!(error["code"], json!(0));
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "{told}"
    );
    let exited = events(
        &mut yuna,
        json!({"seat": SEAT, "after": start, "kinds": ["program_exited"], "wait_ms": 20_000}),
    );
    assert_eq!(
        exited["events"][0],
        json!({"seq": exited["events"][0]["seq"], "time_ns": exited["events"][0]["time_ns"],
               "kind": "program_exited", "program": id, "exit_code": 0, "signal": null}),
        "{exited}\n{}",
        yuna.log()
    );
    assert_eq!(program(&mut yuna, 0)["protocol_error"], error);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// `spawn log` reads a program's output by offsets, and its newest bytes by default; after
/// 3 MiB of output it keeps the first 256 KiB and the last 1 MiB, counts the rest as dropped,
/// and never gives bytes across what it dropped.
#[test]
fn a_programs_log_is_read_by_offsets_and_keeps_its_head_and_tail() {
    use yuna::mcp::{DEFAULT_LOG_READ, LOG_HEAD, LOG_TAIL, MAX_LOG_READ};
    let mut yuna = Yuna::start("log");
    let flood = 3 << 20;
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", format!(
            "printf 'first line\\n'; head -c {flood} /dev/zero | tr '\\000' x; printf '\\nlast line\\n'"
        )]}),
    );
    let id = program_id(&started);
    let read = |yuna: &mut Yuna, extra: Value| {
        let mut arguments = json!({"action": "log", "seat": SEAT, "program": id});
        for (name, value) in extra.as_object().cloned().unwrap_or_default() {
            arguments[name] = value;
        }
        let result = yuna.call("spawn", arguments);
        assert_eq!(result["isError"], json!(false), "{result}");
        result["json"].clone()
    };
    let size = 11 + flood + 11;
    let tail = wait_for("the end of the program's output", || {
        let tail = read(&mut yuna, json!({}));
        (tail["ended"] == json!(true)).then_some(tail)
    });
    assert_eq!(tail["size"], json!(size));
    assert_eq!(tail["dropped"], json!(size - LOG_HEAD - LOG_TAIL));
    assert_eq!(tail["to"], json!(size));
    assert_eq!(tail["from"], json!(size - DEFAULT_LOG_READ));
    let text = tail["text"].as_str().expect("a text");
    assert!(
        text.ends_with("xxx\nlast line\n"),
        "{}",
        &text[text.len() - 40..]
    );

    let head = read(&mut yuna, json!({"from": 0, "max_bytes": 11}));
    assert_eq!(head["text"], json!("first line\n"));
    assert_eq!(
        (head["from"].clone(), head["to"].clone()),
        (json!(0), json!(11))
    );
    // The head's last bytes, never those after it, which were dropped.
    let edge = read(&mut yuna, json!({"from": LOG_HEAD - 5, "max_bytes": 100}));
    assert_eq!(edge["text"], json!("xxxxx"));
    assert_eq!(edge["to"], json!(LOG_HEAD));
    // A start in what was dropped moves to the first byte kept after it.
    let gap = read(&mut yuna, json!({"from": LOG_HEAD}));
    assert_eq!(gap["from"], json!(size - LOG_TAIL));
    assert_eq!(gap["to"], json!(size - LOG_TAIL + DEFAULT_LOG_READ));
    // The whole tail, read with the most max_bytes, in two: its text block would pass 1 MiB with
    // its line ends, 3 bytes each in the reply's line, and the read's other fields, so that the
    // newest read starts later, still ending at the last byte, and a read from the tail's start
    // gives the bytes before it (ADR-0179).
    let whole_tail = read(&mut yuna, json!({"max_bytes": MAX_LOG_READ}));
    assert_eq!(whole_tail["to"], json!(size));
    let newest_from = whole_tail["from"].as_u64().expect("from");
    assert!(newest_from > size - LOG_TAIL, "{newest_from}");
    let before = read(
        &mut yuna,
        json!({"from": size - LOG_TAIL, "max_bytes": newest_from - (size - LOG_TAIL)}),
    );
    assert_eq!(before["to"], json!(newest_from));
    let tail_text = format!(
        "{}{}",
        before["text"].as_str().expect("a text"),
        whole_tail["text"].as_str().expect("a text")
    );
    assert_eq!(tail_text.len(), LOG_TAIL as usize);
    assert!(tail_text.ends_with("xxx\nlast line\n"), "{tail_text:.40}");
    let past = read(&mut yuna, json!({"from": size + 10}));
    assert_eq!(
        (past["from"].clone(), past["text"].clone()),
        (json!(size), json!(""))
    );
    for refused in [json!(0), json!(MAX_LOG_READ + 1)] {
        let call = json!({"action": "log", "seat": SEAT, "program": id, "max_bytes": refused});
        assert_eq!(yuna.call("spawn", call)["isError"], json!(true));
    }
    let unknown = json!({"action": "log", "seat": SEAT, "program": 99});
    assert_eq!(yuna.call("spawn", unknown)["isError"], json!(true));
    let listed = program(&mut yuna, 0);
    assert_eq!(listed["log_bytes"], json!(LOG_HEAD + LOG_TAIL));
    assert_eq!(listed["log_dropped"], tail["dropped"]);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The bytes a reply line takes, its newline included, written again from `result`, a
/// `tools/call`'s result as `Yuna::call` gives it: serde_json writes a value one way, so that it
/// is the line Yuna wrote.
fn reply_line_length(id: u64, result: &Value) -> usize {
    let mut result = result.clone();
    if let Some(fields) = result.as_object_mut() {
        fields.remove("json");
    }
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
    serde_json::to_vec(&reply).expect("a reply").len() + 1
}

/// The bytes a result's text block takes in its reply's line, its quotes apart.
fn text_block_length(result: &Value) -> usize {
    let text = result["content"][0]["text"].as_str().expect("a text block");
    serde_json::to_string(text).expect("a string").len() - 2
}

/// `spawn log` of 1 MiB of a terminal's colour codes, and of 1 MiB with invalid UTF-8, read with
/// the most `max_bytes` from its start: each reply's text block stays within 1 MiB, its line
/// within 1 MiB and its envelope, and reading on from each `to` until the end gives back every
/// byte the program wrote, once, as lossy UTF-8 (ADR-0179).
#[test]
fn a_logs_reads_stay_within_1_mib_and_read_on_from_to() {
    use yuna::mcp::{MAX_LOG_READ, MAX_TEXT_REPLY};
    let mut yuna = Yuna::start("log-bounded");
    let colours = b"\x1b[31m".repeat((1 << 20) / 5 + 1)[..1 << 20].to_vec();
    let invalid: Vec<u8> = (0..1_u32 << 20)
        .map(|n| match n % 7 {
            0 => 0xFF,
            1 => 0xC3,
            2 => b'"',
            3 => 0x01,
            4 => 0xE2,
            5 => 0x82,
            _ => b'a',
        })
        .collect();
    for (name, bytes) in [("colours", colours), ("invalid", invalid)] {
        let file = yuna.folder.join(name);
        fs::write(&file, &bytes).expect("the program's output");
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["cat", file]}),
        );
        let id = program_id(&started);
        let size = bytes.len() as u64;
        let log = |yuna: &mut Yuna, from: u64| {
            let arguments = json!({"action": "log", "seat": SEAT, "program": id, "from": from,
                                   "max_bytes": MAX_LOG_READ});
            let call = yuna.next_id;
            let result = yuna.call("spawn", arguments);
            assert_eq!(result["isError"], json!(false), "{result:.300}");
            (call, result)
        };
        wait_for("the program's whole output", || {
            let (_, result) = log(&mut yuna, size);
            (result["json"]["ended"] == json!(true) && result["json"]["size"] == json!(size))
                .then_some(())
        });
        let mut from = 0;
        let mut reads = 0;
        while from < size {
            let (call, result) = log(&mut yuna, from);
            let block = text_block_length(&result);
            let line = reply_line_length(call, &result);
            if reads == 0 {
                eprintln!("{name}: a text block of {block} bytes, a line of {line}");
            }
            assert!(block <= MAX_TEXT_REPLY, "{name}: {block}");
            assert!(line <= MAX_TEXT_REPLY + 512, "{name}: {line}");
            let read = &result["json"];
            assert_eq!(read["from"], json!(from), "{name}");
            let to = read["to"].as_u64().expect("to");
            assert!(to > from, "{name}");
            let text = String::from_utf8_lossy(&bytes[from as usize..to as usize]);
            assert_eq!(read["text"], json!(text), "{name} from {from}");
            from = to;
            reads += 1;
        }
        assert!(reads > 1, "{name}: cut by its cost");
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// `spawn list` of the 128 programs Yuna keeps, each started with an argument of 120 KiB of
/// control characters, stays under `MAX_REPLY`: each command is cut to its first 4 KiB, and
/// `command_bytes` gives its whole length (ADR-0179).
#[test]
fn a_program_list_of_long_commands_stays_under_the_bound() {
    use yuna::mcp::{MAX_KEPT, MAX_REPLY};
    let mut yuna = Yuna::start("long-commands");
    let argument = "\u{1}".repeat(120 << 10);
    for _ in 0..MAX_KEPT {
        wait_for("a start under the bound of programs running", || {
            let started = yuna.call(
                "spawn",
                json!({"action": "start", "seat": SEAT, "command": ["true", argument]}),
            );
            if started["isError"] == json!(false) {
                return Some(());
            }
            let reason = started["content"][0]["text"].as_str().unwrap_or_default();
            assert!(reason.contains("run already"), "{reason}\n{}", yuna.log());
            None
        });
    }
    let call = yuna.next_id;
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    let line = reply_line_length(call, &listed);
    eprintln!("spawn list of {MAX_KEPT} long commands: a line of {line} bytes");
    assert!(line <= MAX_REPLY, "{line}");
    let programs = listed["json"]["programs"].as_array().expect("a list");
    assert_eq!(programs.len(), MAX_KEPT);
    for program in programs {
        assert_eq!(
            program["command_bytes"],
            json!(4 + (120 << 10)),
            "{program:.200}"
        );
        assert_eq!(program["command"], json!(["true", "\u{1}".repeat(4_090)]));
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The `_meta` Codex 0.174.0 sends with every request, as it was seen on the wire on 2026-12-13
/// ([survey](../../../docs/survey.md#the-clients-on-the-wire)).
fn codex_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo":
            {"name": "codex-mcp-client", "title": "Codex", "version": "0.174.0"},
        "io.modelcontextprotocol/clientCapabilities": {
            "experimental": {"codex/auth-change": {}},
            "extensions": {"codex/connection-lease": {}},
            "elicitation": {"form": {}, "url": {}},
        },
    })
}

/// Codex 0.174.0's requests, replayed as it sends them, are served as it reads them: it opens
/// with `server/discover` and stays in 2026-07-28 only if the server lists that revision; it
/// gives its model a result's `structuredContent` alone when there is one, so a capture's image
/// reaches it only in a result without it (ADR-0178); and it closes its connection on a line
/// over 8 MiB (ADR-0179). Its name is logged. Codex itself was not run: its model needs an
/// account the owner does not have now.
#[test]
fn codex_0_174s_requests_are_served_as_it_reads_them() {
    const CODEX_LINE_LIMIT: usize = 8 << 20;
    let mut yuna = Yuna::start_without_seat("codex-replay");
    let line_of = |yuna: &mut Yuna, id: u64, method: &str, mut params: Value| {
        params["_meta"] = codex_meta();
        if method == "tools/list" {
            params["_meta"]["progressToken"] = json!(0);
        }
        yuna.send_message(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let reply = yuna.reply_to(id, method);
        let length = serde_json::to_vec(&reply).expect("a reply").len() + 1;
        assert!(length <= CODEX_LINE_LIMIT, "{method}: {length} bytes");
        assert!(reply.get("error").is_none(), "{method}: {reply}");
        reply["result"].clone()
    };
    let discovered = line_of(&mut yuna, 0, "server/discover", json!({}));
    assert!(
        discovered["supportedVersions"]
            .as_array()
            .is_some_and(|versions| versions.contains(&json!("2026-07-28"))),
        "{discovered}"
    );
    let listed = line_of(&mut yuna, 1, "tools/list", json!({}));
    assert!(
        listed["tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty()),
        "{listed}"
    );
    let created = line_of(
        &mut yuna,
        2,
        "tools/call",
        json!({"name": "seat", "arguments": {"action": "create"}}),
    );
    assert_eq!(
        tool_result::result_json(&created)["seat"],
        json!(SEAT),
        "{created}"
    );
    let captured = line_of(
        &mut yuna,
        3,
        "tools/call",
        json!({"name": "capture", "arguments": {"seat": SEAT}}),
    );
    assert_eq!(captured["isError"], json!(false), "{captured}");
    assert!(captured.get("structuredContent").is_none(), "{captured}");
    assert_eq!(captured["content"][0]["type"], json!("text"));
    assert_eq!(captured["content"][1]["type"], json!("image"));
    assert_eq!(captured["content"][1]["mimeType"], json!("image/png"));
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    let log = yuna.log();
    let told: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("the MCP client"))
        .collect();
    assert_eq!(told.len(), 1, "{log}");
    assert!(told[0].contains("\"codex-mcp-client\""), "{}", told[0]);
    assert!(told[0].contains("\"0.174.0\""), "{}", told[0]);
    assert!(told[0].contains("\"2026-07-28\""), "{}", told[0]);
}

/// The client's identity is logged once, at the first request that carries one with a name,
/// `initialize`'s `clientInfo` here: its name and version, each cut to 128 bytes and escaped, so
/// that a client's text cannot forge a line of Yuna's log, and the revision the request names.
/// Earlier requests whose identity has no name, or an empty one, log nothing and do not stop it;
/// a later request that carries another, in 2026-07-28's `_meta`, logs nothing more.
#[test]
fn the_clients_identity_is_logged_once_cut_and_escaped() {
    let mut yuna = Yuna::start_without_seat("client-identity");
    for (id, nameless) in [
        (98, json!({"version": "0.9-nameless"})),
        (99, json!({"name": "", "version": "0.9-empty"})),
    ] {
        yuna.send_message(
            &json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                    "io.modelcontextprotocol/clientInfo": nameless,
                },
            }}),
        );
        yuna.reply_to(id, "tools/list");
    }
    let name = format!("agent\n INFO yuna: forged {}", "n".repeat(300));
    let version = "1.2.3\u{1b}[31m";
    yuna.send_message(
        &json!({"jsonrpc": "2.0", "id": 100, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": name, "version": version},
        }}),
    );
    let initialized = yuna.reply_to(100, "initialize");
    assert_eq!(
        initialized["result"]["protocolVersion"],
        json!("2025-11-25")
    );
    yuna.send_message(
        &json!({"jsonrpc": "2.0", "id": 101, "method": "tools/list", "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name": "second-client", "version": "9"},
            },
        }}),
    );
    yuna.reply_to(101, "tools/list");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    let log = yuna.log();
    let told: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("the MCP client"))
        .collect();
    assert_eq!(told.len(), 1, "{log}");
    let line = told[0];
    assert!(line.contains(&format!("{:?}", &name[..128])), "{line}");
    assert!(!line.contains(&format!("{:?}", &name[..129])), "{line}");
    assert!(line.contains(&format!("{version:?}")), "{line}");
    assert!(line.contains("\"2025-06-18\""), "{line}");
    assert!(!line.contains('\u{1b}'), "escaped: {line:?}");
    // Its newline escaped, the forged line stays inside the identity's.
    let forged: Vec<&str> = log.lines().filter(|line| line.contains("forged")).collect();
    assert_eq!(forged, [line], "{log}");
    assert!(!log.contains("second-client"), "{log}");
    assert!(!log.contains("0.9-"), "{log}");
}

/// What a call refused past the 32 MiB that may be reserved says Yuna holds for its client's
/// calls, as `Server::promised` counts it, and how many calls that wait reserve it.
fn taken(refused: &Value) -> (usize, usize) {
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let reason = refused["content"][0]["text"].as_str().unwrap_or_default();
    let number_before = |marker: &str| -> usize {
        let end = reason
            .find(marker)
            .unwrap_or_else(|| panic!("{marker:?} in {reason}"));
        let digits = reason[..end].rsplit(' ').next().unwrap_or_default();
        digits
            .parse()
            .unwrap_or_else(|_| panic!("{digits:?} before {marker:?} in {reason}"))
    };
    (
        number_before(" are taken"),
        number_before(" calls that wait"),
    )
}

/// A seat's closing that waits for its processes is never refused, even when what it reserves
/// does not fit, and counts among what Yuna holds for its client (ADR-0179). `rest` waits of
/// every seat fill the 32 MiB that may be reserved: 30 of 1 MiB, then a 31st whose request's id,
/// a long string, sizes its reservation so that 1,000 bytes are left, less than a closing's
/// answer alone takes. The calls refused meanwhile tell what is taken, as `Server::promised`
/// counts it. The seat closes all the same, its program ignoring SIGTERM making it wait;
/// meanwhile a call is refused with 32 calls counted, the closing among them, its reservation
/// taking what is held past 32 MiB. The closing is answered once its program is killed, and gives
/// its reservation back.
#[test]
fn a_seats_closing_is_never_refused_and_counts_among_what_is_reserved() {
    use yuna::mcp::{MAX_PROMISED, MAX_TEXT_REPLY};
    let mut yuna = Yuna::start("closing-reserved");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT,
               "command": ["sh", "-c", "trap '' TERM; sleep 600"]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    let waits: Vec<u64> = (0..30)
        .map(|_| yuna.send("rest", json!({"wait_ms": 40_000})))
        .collect();
    // A capture reserves 5 MB, more than is left: refused, it tells what the waits take.
    let (thirty, calls) = taken(&yuna.call("capture", json!({"seat": SEAT})));
    assert_eq!(calls, 30);
    // Each wait reserves the envelope, its id and 1 MiB.
    let ids: usize = waits.iter().map(|id| id.to_string().len()).sum();
    assert_eq!((thirty - ids) % 30, 0, "{thirty}");
    let envelope = (thirty - ids) / 30 - MAX_TEXT_REPLY;
    let left = 1_000;
    let sized = "x".repeat(MAX_PROMISED - thirty - left - envelope - MAX_TEXT_REPLY - 2);
    yuna.send_message(&json!({
        "jsonrpc": "2.0", "id": sized, "method": "tools/call",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            },
            "name": "rest",
            "arguments": {"wait_ms": 40_000},
        }
    }));
    let (full, calls) = taken(&yuna.call("rest", json!({"wait_ms": 40_000})));
    assert_eq!((calls, MAX_PROMISED - full), (31, left));

    let asked = Instant::now();
    let closing = yuna.send("seat", json!({"action": "close", "seat": SEAT}));
    let (closing_too, calls) = taken(&yuna.call("rest", json!({"wait_ms": 40_000})));
    assert_eq!(calls, 32);
    assert!(closing_too > MAX_PROMISED, "{closing_too}");
    // Its answer at its widest, 65,681 bytes, with the envelope and its id.
    assert_eq!(
        closing_too - full,
        envelope + 65_681 + closing.to_string().len()
    );
    let closed = tool_result::with_json(yuna.reply_to(closing, "seat close")["result"].clone());
    assert_eq!(closed["isError"], json!(false), "{closed}");
    assert_eq!(closed["json"]["closed"], json!(SEAT));
    assert!(
        asked.elapsed() >= yuna::mcp::END_GRACE,
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(
        taken(&yuna.call("rest", json!({"wait_ms": 40_000}))),
        (full, 31),
        "the closing answered gave its reservation back"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The environment a test's real application gets, through `spawn`'s `env`: the tests' pinned
/// one, GTK 4's and GTK 3's cursor that never blinks and animations off, and `extra` over it.
fn pinned_environment(yuna: &Yuna, extra: &[(&str, String)]) -> BTreeMap<String, String> {
    let home = yuna.folder.join("home");
    for version in ["gtk-4.0", "gtk-3.0"] {
        let settings = home.join("config").join(version);
        fs::create_dir_all(&settings).expect("GTK's settings folder");
        fs::write(
            settings.join("settings.ini"),
            "[Settings]\ngtk-cursor-blink=false\ngtk-enable-animations=false\n",
        )
        .expect("GTK's settings");
    }
    let mut env: BTreeMap<String, String> = application_environment(&home)
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned()))
        .collect();
    env.extend(
        extra
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone())),
    );
    env
}

/// GTK 4's variables: Wayland, its Vulkan renderer on lavapipe, as `tests/applications.rs` runs it.
fn gtk_variables() -> Vec<(&'static str, String)> {
    vec![
        ("GDK_BACKEND", "wayland".to_owned()),
        ("GSK_RENDERER", "vulkan".to_owned()),
    ]
}

/// Qt's QML runner's variables on `platform`, `wayland` or `xcb`, as `tests/applications.rs`
/// gives them.
fn qt_variables(platform: &str) -> Vec<(&'static str, String)> {
    vec![
        ("QT_QPA_PLATFORM", platform.to_owned()),
        ("QT_PLUGIN_PATH", shell_variable("YUNA_QT_PLUGINS")),
        ("QML_IMPORT_PATH", shell_variable("YUNA_QML_IMPORTS")),
        ("QSG_RHI_BACKEND", "opengl".to_owned()),
        ("QT_FORCE_STDERR_LOGGING", "1".to_owned()),
    ]
}

/// The QML scene of the accessibility tests: a button named "Press me" that becomes "Pressed".
fn accessible_scene() -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/accessible.qml")
        .display()
        .to_string()
}

impl Yuna {
    /// Starts `command` on `seat` through `spawn`, with `env`, on the seat's accessibility bus
    /// when `accessibility`; gives the program, as `spawn` tells it.
    fn start_program(
        &mut self,
        seat: u64,
        command: &[&str],
        env: &BTreeMap<String, String>,
        accessibility: bool,
    ) -> Value {
        let started = self.call(
            "spawn",
            json!({"action": "start", "seat": seat, "command": command, "env": env,
                   "accessibility": accessibility}),
        );
        assert_eq!(
            started["isError"],
            json!(false),
            "{started}\n{}",
            self.log()
        );
        started["json"]["program"].clone()
    }

    /// Calls `accessibility` and gives its result, which must not have failed.
    fn accessible_nodes(&mut self, arguments: Value) -> Value {
        let found = self.call("accessibility", arguments.clone());
        assert_eq!(
            found["isError"],
            json!(false),
            "{arguments}: {found}\n{}",
            self.log()
        );
        found["json"].clone()
    }
}

/// The first node of `found`, an `accessibility` result, and its rectangle's centre, which a
/// pointer clicks.
fn first_node_centre(found: &Value, what: &str) -> (Value, f64, f64) {
    let node = found["nodes"][0].clone();
    let rect = &node["rect"];
    let (Some(x), Some(y), Some(width), Some(height)) = (
        rect["x"].as_f64(),
        rect["y"].as_f64(),
        rect["width"].as_f64(),
        rect["height"].as_f64(),
    ) else {
        panic!("{what} has no rectangle: {found}");
    };
    (node, x + width / 2.0, y + height / 2.0)
}

/// The `dbus-daemon` processes whose parent is `yuna`: its seats' buses, two a seat.
fn daemons_of(yuna: i32) -> Vec<i32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let name = fs::read_to_string(entry.path().join("comm")).ok()?;
            (name.trim() == "dbus-daemon" && parent_of(pid) == Some(yuna)).then_some(pid)
        })
        .collect()
}

/// The `dbus-daemon` of seat `seat`'s bus whose folder is `seat-<seat>.<suffix>`, `a11y` or
/// `session`, among `yuna`'s children, as its command line names its configuration.
fn bus_daemon(yuna: i32, seat: u64, suffix: &str) -> Option<i32> {
    let configuration = format!("seat-{seat}.{suffix}/bus.conf");
    daemons_of(yuna).into_iter().find(|pid| {
        fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|command| String::from_utf8_lossy(&command).contains(&configuration))
    })
}

/// A variable program `log` printed as `name=value` with `env`, or none once it printed its
/// environment without it.
fn printed_variable(log: &std::path::Path, name: &str) -> Option<String> {
    let output = wait_for("the program's environment", || {
        let output = fs::read_to_string(log).ok()?;
        output.contains("\nYUNA_SEAT=").then_some(output)
    });
    output
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_owned)
}

/// An agent finds a GTK 4 button through MCP alone and presses it: gtk4-demo's Dialogs window,
/// started with accessibility, has a button named "Message Dialog", found by a part of its name
/// in any case and its role, with a rectangle on its output; `pointer` clicks the rectangle's
/// centre, and the dialog the button opens, "Test message", is read through `accessibility`
/// again, a window of its own. The same program started without accessibility is not on the bus,
/// and the tool says so.
#[test]
fn an_agent_finds_a_gtk_button_by_its_name_and_presses_it_at_its_centre() {
    let mut yuna = Yuna::start("a11y-gtk");
    let env = pinned_environment(&yuna, &gtk_variables());
    let demo = yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &env, true);
    assert_eq!(demo["accessibility"], json!(true), "{demo}");
    let found = yuna.accessible_nodes(json!({
        "seat": SEAT, "role": "button", "name": "message dialog", "wait_ms": 40_000
    }));
    let (button, x, y) = first_node_centre(&found, "the Message Dialog button");
    // GTK names it without its mnemonic's underscore.
    assert_eq!(button["name"], json!("Message Dialog"), "{found}");
    assert_eq!(button["app"], demo["pid"], "{found}");
    assert!(
        button["states"]
            .as_array()
            .is_some_and(|states| states.contains(&json!("showing"))),
        "{found}"
    );
    let window = button["window"].clone();
    assert!(window.is_u64(), "{found}");
    eprintln!("GTK 4's button: {button}");

    let windows_before = yuna.call("windows", json!({"seat": SEAT}))["json"]["windows"]
        .as_array()
        .map_or(0, Vec::len);
    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": SEAT, "x": x, "y": y, "output": button["output"]}),
    );
    assert_eq!(clicked["json"]["pointer"]["window"], window, "{clicked}");
    let dialog = yuna.accessible_nodes(json!({
        "seat": SEAT, "name": "Test message", "wait_ms": 30_000
    }));
    assert!(
        !dialog["nodes"].as_array().is_none_or(Vec::is_empty),
        "{dialog}"
    );
    let windows_after = wait_for("the dialog's window", || {
        let listed = yuna.call("windows", json!({"seat": SEAT}));
        let count = listed["json"]["windows"].as_array().map_or(0, Vec::len);
        (count > windows_before).then_some(count)
    });
    assert!(windows_after > windows_before);

    // The dialog's own button, in a window of its own that floats over the first: its rectangle
    // is placed from that window, and its click closes the dialog.
    let cancel = yuna.accessible_nodes(json!({
        "seat": SEAT, "role": "button", "name": "cancel", "wait_ms": 30_000
    }));
    let (cancel_button, x, y) = first_node_centre(&cancel, "the dialog's Cancel button");
    eprintln!("GTK 4's dialog's button: {cancel_button}");
    assert_ne!(cancel_button["window"], window, "{cancel}");
    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": SEAT, "x": x, "y": y, "output": cancel_button["output"]}),
    );
    assert_eq!(
        clicked["json"]["pointer"]["window"], cancel_button["window"],
        "{clicked}"
    );
    wait_for("the dialog's end", || {
        let listed = yuna.call("windows", json!({"seat": SEAT}));
        let count = listed["json"]["windows"].as_array().map_or(0, Vec::len);
        (count == windows_before).then_some(())
    });

    // Without accessibility, the same program is not on the bus, and is said not to be.
    let plain = yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &env, false);
    let plain_pid = plain["pid"].clone();
    wait_for("the plain demo's window", || {
        let listed = yuna.call("windows", json!({"seat": SEAT, "pid": plain_pid}));
        (!listed["json"]["windows"].as_array()?.is_empty()).then_some(())
    });
    let refused = yuna.call("accessibility", json!({"seat": SEAT, "pid": plain_pid}));
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let text = refused["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        text.contains("is not on seat 2's accessibility bus")
            && text.contains("accessibility: true"),
        "{text}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The state letter `/proc/<pid>/stat` gives a process: `T` while it is stopped.
fn state_of(pid: i32) -> Option<char> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat[stat.rfind(')')? + 1..].trim_start().chars().next()
}

/// The CPU time process `pid` has used, in clock ticks: its user and system times.
fn cpu_ticks(pid: i32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("the process");
    let after_name = &stat[stat.rfind(')').expect("a name") + 1..];
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    fields[11].parse::<u64>().expect("utime") + fields[12].parse::<u64>().expect("stime")
}

/// A frozen program stops: its process is stopped and its output stops growing, `spawn list`
/// gives it a run_percent of 0; thawed, it runs and writes again.
#[test]
fn a_frozen_program_stops_and_thaws() {
    let mut yuna = Yuna::start("freeze");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "while :; do echo tick; sleep 0.02; done"
        ]}),
    );
    let id = program_id(&started);
    let pid = started["json"]["program"]["pid"].as_i64().expect("a pid") as i32;
    let written = |yuna: &mut Yuna| program(yuna, 0)["log_bytes"].as_u64().unwrap_or(0);
    wait_for("its first ticks", || (written(&mut yuna) > 0).then_some(()));
    let frozen = yuna.call(
        "spawn",
        json!({"action": "freeze", "seat": SEAT, "program": id}),
    );
    assert_eq!(
        frozen["json"]["program"]["run_percent"],
        json!(0),
        "{frozen}"
    );
    wait_for("its stop", || (state_of(pid) == Some('T')).then_some(()));
    std::thread::sleep(Duration::from_millis(100));
    let before = written(&mut yuna);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(written(&mut yuna), before, "a frozen program wrote");
    assert_eq!(state_of(pid), Some('T'));
    let thawed = yuna.call(
        "spawn",
        json!({"action": "thaw", "seat": SEAT, "program": id}),
    );
    assert_eq!(thawed["json"]["program"]["run_percent"], json!(100));
    wait_for("its ticks again", || {
        (written(&mut yuna) > before).then_some(())
    });
    let unknown = yuna.call(
        "spawn",
        json!({"action": "freeze", "seat": SEAT, "program": 9}),
    );
    assert_eq!(unknown["isError"], json!(true));
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Finds Qt's button named "Press me" on `seat`, clicks its centre through `pointer`, and reads
/// its new name, "Pressed", through `accessibility`: Qt's state change seen again.
fn press_qt_button(yuna: &mut Yuna, seat: u64, qml: &Value) -> Value {
    let found = yuna.accessible_nodes(json!({
        "seat": seat, "role": "button", "name": "Press me", "wait_ms": 40_000
    }));
    let (button, x, y) = first_node_centre(&found, "Qt's button");
    assert_eq!(button["app"], qml["pid"], "{found}");
    eprintln!("Qt's button on seat {seat}: {button}");
    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": seat, "x": x, "y": y, "output": button["output"]}),
    );
    assert_eq!(
        clicked["json"]["pointer"]["window"], button["window"],
        "{clicked}"
    );
    let pressed = yuna.accessible_nodes(json!({
        "seat": seat, "role": "button", "name": "Pressed", "wait_ms": 30_000
    }));
    assert_eq!(pressed["nodes"][0]["name"], json!("Pressed"), "{pressed}");
    button
}

/// The same for Qt 6 on Wayland: a QML button away from its window's corner, whose name changes
/// once pressed.
#[test]
fn an_agent_finds_a_qt_button_and_reads_its_new_name_once_pressed() {
    let mut yuna = Yuna::start("a11y-qt");
    let env = pinned_environment(&yuna, &qt_variables("wayland"));
    let scene = accessible_scene();
    let qml = yuna.start_program(SEAT, &["qml", &scene], &env, true);
    let button = press_qt_button(&mut yuna, SEAT, &qml);
    // The QML scene places it at (200, 180) in its window, 240 × 80.
    assert_eq!(button["rect"]["width"], json!(240.0), "{button}");
    assert_eq!(button["rect"]["height"], json!(80.0), "{button}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// And for Qt on X11, through the seat's Xwayland at scale 1.5: Qt counts in its own logical
/// pixels, X11's divided by its device pixel ratio, 1.5, which are Yuna's logical units.
#[test]
fn an_agent_finds_and_presses_a_qt_button_on_x11_at_one_and_a_half() {
    let mut yuna = Yuna::start("a11y-x11");
    let created = yuna.call(
        "seat",
        json!({"action": "create", "width": 1920, "height": 1080, "scale": 1.5}),
    );
    let seat = created["json"]["seat"]
        .as_u64()
        .unwrap_or_else(|| panic!("{created}"));
    let env = pinned_environment(&yuna, &qt_variables("xcb"));
    let scene = accessible_scene();
    let qml = yuna.start_program(seat, &["qml", &scene], &env, true);
    let button = press_qt_button(&mut yuna, seat, &qml);
    let windows = yuna.call("windows", json!({"seat": seat}));
    assert_eq!(
        windows["json"]["windows"][0]["shell"],
        json!("x11"),
        "{windows}"
    );
    assert_eq!(button["rect"]["width"], json!(240.0), "{button}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Creates a seat of one 1920 × 1080 output at scale 1.5 beside [`SEAT`], at scale 1, and gives
/// both: the scales a node's rectangle is checked at (ADR-0195).
fn seats_at_one_and_one_and_a_half(yuna: &mut Yuna) -> [u64; 2] {
    let created = yuna.call(
        "seat",
        json!({"action": "create", "width": 1920, "height": 1080, "scale": 1.5}),
    );
    let half = created["json"]["seat"]
        .as_u64()
        .unwrap_or_else(|| panic!("{created}"));
    [SEAT, half]
}

/// The number of windows on `seat`.
fn window_count(yuna: &mut Yuna, seat: u64) -> usize {
    let listed = yuna.call("windows", json!({"seat": seat}));
    listed["json"]["windows"].as_array().map_or(0, Vec::len)
}

/// Clicks the centre of `found`'s first node through `pointer`, which must land on its window,
/// and gives that node.
fn click_first_node(yuna: &mut Yuna, seat: u64, found: &Value, what: &str) -> Value {
    let (node, x, y) = first_node_centre(found, what);
    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": seat, "x": x, "y": y, "output": node["output"]}),
    );
    assert_eq!(
        clicked["json"]["pointer"]["window"], node["window"],
        "{what}: {clicked}\n{found}"
    );
    node
}

/// GTK 3's button is clicked right at scales 1 and 1.5 through `backend`, `wayland` or `x11`
/// (ADR-0195): gtk3-demo's Dialogs window, its "Message Dialog" button found by name and clicked
/// at its rectangle's centre, opens the message dialog, a window more on its seat. On Wayland,
/// GTK 3 counts from its surface, past the shadow it keeps while tiled; on X11, in X11 pixels,
/// 1.5 times Yuna's units at 1.5. A click beside the button opens nothing.
fn gtk_3s_button_is_clicked_right(backend: &str) {
    let mut yuna = Yuna::start(&format!("a11y-gtk3-{backend}"));
    let env = pinned_environment(&yuna, &[("GDK_BACKEND", backend.to_owned())]);
    for seat in seats_at_one_and_one_and_a_half(&mut yuna) {
        let demo = yuna.start_program(seat, &["gtk3-demo", "--run=dialog"], &env, true);
        let found = yuna.accessible_nodes(json!({
            "seat": seat, "pid": demo["pid"], "role": "button", "name": "Message Dialog",
            "wait_ms": 40_000
        }));
        let before = window_count(&mut yuna, seat);
        let button = click_first_node(&mut yuna, seat, &found, "GTK 3's button");
        eprintln!("GTK 3's button on {backend}, seat {seat}: {button}");
        wait_for("the message dialog", || {
            (window_count(&mut yuna, seat) > before).then_some(())
        });
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

#[test]
fn gtk_3s_button_is_clicked_right_on_wayland() {
    gtk_3s_button_is_clicked_right("wayland");
}

#[test]
fn gtk_3s_button_is_clicked_right_on_x11() {
    gtk_3s_button_is_clicked_right("x11");
}

/// The wake-ups Yuna counted in its last `counters` line, at the `debug` level.
fn wakeups(log: &str) -> u64 {
    log.lines()
        .rev()
        .filter(|line| line.contains(" counters "))
        .find_map(|line| {
            line.split_whitespace()
                .find_map(|field| field.strip_prefix("wakeups="))
                .and_then(|count| count.parse().ok())
        })
        .unwrap_or(0)
}

/// The clock ticks a second of `/proc/<pid>/stat`'s CPU times: Linux's `USER_HZ`, 100 on every
/// architecture Yuna builds for.
const TICKS_A_SECOND: f64 = 100.0;

/// A busy program slowed to 50 % runs half of the time: sampled every 3 ms over 2 s, it is
/// stopped in 0.4 to 0.6 of the samples, and its CPU time is at most 0.6 of the time elapsed,
/// the tenth above a half for the timer's lag and the ticks' grain, never measured against a
/// free run, which another test's load would move. It is stopped and continued by Yuna's timer,
/// 20 times a second, and Yuna wakes for those alone: SIGCHLD does not wake it when its child
/// stops or continues (`SA_NOCLDSTOP`), which would double the wake-ups.
#[test]
fn a_slowed_program_runs_half_the_time_and_its_stops_wake_nothing() {
    let mut yuna = Yuna::launch("slow", None, &[("YUNA_LOG", "debug")]);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT));
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", "while :; do :; done"]}),
    );
    let id = program_id(&started);
    let pid = started["json"]["program"]["pid"].as_i64().expect("a pid") as i32;
    let slowed = yuna.call(
        "spawn",
        json!({"action": "slow", "seat": SEAT, "program": id, "run_percent": 50}),
    );
    std::thread::sleep(Duration::from_millis(100));
    let woke_before = wakeups(&yuna.log());
    let ticks_before = cpu_ticks(pid);
    let began = Instant::now();
    let mut stopped_samples = 0;
    let mut samples = 0;
    while began.elapsed() < Duration::from_secs(2) {
        samples += 1;
        stopped_samples += u32::from(state_of(pid) == Some('T'));
        std::thread::sleep(Duration::from_millis(3));
    }
    let ticks = cpu_ticks(pid) - ticks_before;
    let woke = wakeups(&yuna.log()) - woke_before;
    let seconds = began.elapsed().as_secs_f64();
    let stopped = f64::from(stopped_samples) / f64::from(samples);
    let cpu = ticks as f64 / TICKS_A_SECOND / seconds;
    let per_second = woke as f64 / seconds;
    eprintln!(
        "slowed: stopped in {stopped:.2} of {samples} samples; CPU {cpu:.2} of the time \
         elapsed, {ticks} ticks in {seconds:.2} s; {per_second:.1} wake-ups a second"
    );
    let thawed = yuna.call(
        "spawn",
        json!({"action": "thaw", "seat": SEAT, "program": id}),
    );
    let refused: Vec<Value> = [0, 100]
        .into_iter()
        .map(|wrong| {
            let call = json!({"action": "slow", "seat": SEAT, "program": id, "run_percent": wrong});
            yuna.call("spawn", call)["isError"].clone()
        })
        .collect();
    // The busy program ends before any assertion, so that a failed one leaves no load behind
    // while `Yuna` drops; the seat's init, which dies with Yuna, would end it too.
    yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    wait_for("the busy program's end", || (!alive(pid)).then_some(()));
    assert_eq!(
        slowed["json"]["program"]["run_percent"],
        json!(50),
        "{slowed}"
    );
    assert!((0.4..=0.6).contains(&stopped), "{stopped}");
    assert!(ticks > 0, "the slowed program never ran");
    assert!(cpu <= 0.6, "{cpu}");
    // 20 a second from the timer; as many again if SIGCHLD woke Yuna at each stop and continue.
    assert!(
        (5.0..=28.0).contains(&per_second),
        "{per_second} wake-ups a second"
    );
    assert_eq!(thawed["json"]["program"]["run_percent"], json!(100));
    assert_eq!(refused, [json!(true), json!(true)]);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A frozen program ends at SIGTERM's time, not SIGKILL's, 2 s later: every path that sends
/// SIGTERM sends SIGCONT after it. `spawn stop`, which sends no SIGKILL, ends it at once; so do
/// a seat's closing and Yuna's stopping.
#[test]
fn a_frozen_program_ends_at_sigterm() {
    use yuna::mcp::END_GRACE;
    let mut yuna = Yuna::start("frozen-end");
    let other = yuna.call("seat", json!({"action": "create"}));
    let other = other["json"]["seat"].clone();
    let mut frozen = Vec::new();
    for seat in [json!(SEAT), json!(SEAT), other.clone()] {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": seat, "command": ["sleep", "600"]}),
        );
        let id = program_id(&started);
        let pid = started["json"]["program"]["pid"].as_i64().expect("a pid") as i32;
        let call = json!({"action": "freeze", "seat": seat, "program": id});
        assert_eq!(yuna.call("spawn", call)["isError"], json!(false));
        wait_for("its stop", || (state_of(pid) == Some('T')).then_some(()));
        frozen.push((id, pid));
    }
    // One frozen whose group is killed outright, not through Yuna, is no longer told frozen.
    let outright = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    let outright_id = program_id(&outright);
    let outright_pid = outright["json"]["program"]["pid"].as_i64().expect("a pid") as i32;
    let call = json!({"action": "freeze", "seat": SEAT, "program": outright_id});
    assert_eq!(yuna.call("spawn", call)["isError"], json!(false));
    wait_for("its stop", || {
        (state_of(outright_pid) == Some('T')).then_some(())
    });
    kill_process(Pid::from_raw(outright_pid).expect("a pid"), Signal::KILL).expect("SIGKILL");
    let killed = wait_for("the killed program's end", || {
        let killed = program(&mut yuna, 2);
        (killed["state"] == json!("killed")).then_some(killed)
    });
    assert_eq!(killed["run_percent"], json!(100), "{killed}");

    let began = Instant::now();
    let stop = json!({"action": "stop", "seat": SEAT, "program": frozen[0].0});
    assert_eq!(yuna.call("spawn", stop)["isError"], json!(false));
    let ended = wait_for("the stopped program's end", || {
        let ended = program(&mut yuna, 0);
        (ended["state"] != json!("running")).then_some(ended)
    });
    assert_eq!(ended["signal"], json!(15), "{ended}");
    assert!(began.elapsed() < END_GRACE / 2, "{:?}", began.elapsed());

    let began = Instant::now();
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    let took = began.elapsed();
    assert!(
        closed["json"]["ended"]
            .as_array()
            .is_some_and(|ended| ended.contains(&json!(frozen[1].1))),
        "{closed}"
    );
    assert!(took < END_GRACE / 2, "{took:?}");

    let began = Instant::now();
    let status = yuna.close_and_wait();
    let took = began.elapsed();
    assert!(status.success(), "{status}\n{}", yuna.log());
    assert!(!alive(frozen[2].1));
    // Its second for the last replies is not waited for: the output is read.
    assert!(took < END_GRACE, "{took:?}");
}

/// The names of the folders in `parent` that a Yuna makes before it gives them their names,
/// `.<prefix><pid>-<n>-starting`: none is left once its folder has its name.
fn staging_folders(parent: &std::path::Path, prefix: &str) -> Vec<String> {
    fs::read_dir(parent)
        .expect("the parent folder")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(&format!(".{prefix}")))
        .collect()
}

/// A `yuna mcp` killed by SIGKILL leaves its folder in `XDG_RUNTIME_DIR`: the next one removes
/// it when it starts, when its lock file's lock is free, whatever pid its name holds, a retry's
/// `yuna-mcp-<pid>-<n>` too, and one with no lock file, which no living Yuna holds. It keeps a
/// folder whose lock is held, though its pid is gone; a link to a folder, which it does not
/// follow; and any other name. A live Yuna holds its own folder's lock.
#[test]
fn an_old_yunas_folder_is_removed_at_start_and_a_living_ones_kept() {
    use yuna::mcp::LOCK_FILE;
    let top = test_folder("stale");
    let runtime = top.join("runtime");
    // Above any pid Linux gives (`pid_max` is 2²² at most), and the test's own, which lives:
    // neither decides.
    let gone = runtime.join("yuna-mcp-999999999");
    let gone_retry = runtime.join("yuna-mcp-999999998-1");
    let gone_living_pid = runtime.join(format!("yuna-mcp-{}", std::process::id()));
    let locked = runtime.join("yuna-mcp-999999997");
    let older = runtime.join("yuna-mcp-999999996");
    let elsewhere = top.join("elsewhere");
    let link = runtime.join("yuna-mcp-999999995");
    let unrelated = runtime.join("yuna-mcp-notes");
    for folder in [
        &gone,
        &gone_retry,
        &gone_living_pid,
        &locked,
        &older,
        &elsewhere,
        &unrelated,
    ] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder.join("logs"))
            .expect("a folder");
        fs::write(folder.join("logs/1.log"), "a log\n").expect("a log");
        if folder != &older {
            fs::write(folder.join(LOCK_FILE), "").expect("a lock file");
        }
    }
    std::os::unix::fs::symlink(&elsewhere, &link).expect("a link");
    let held = fs::File::open(locked.join(LOCK_FILE)).expect("the lock file");
    held.try_lock().expect("the lock, as a live Yuna holds it");

    let mut yuna = Yuna::start_in(top);
    assert_eq!(yuna.runtime_dir(), runtime);
    for removed in [&gone, &gone_retry, &gone_living_pid, &older] {
        assert!(
            !removed.exists(),
            "{} is left\n{}",
            removed.display(),
            yuna.log()
        );
    }
    for kept in [&locked, &unrelated] {
        assert!(kept.join("logs").exists(), "{} is gone", kept.display());
    }
    assert!(fs::symlink_metadata(&link).is_ok_and(|link| link.file_type().is_symlink()));
    assert!(elsewhere.join("logs/1.log").exists());
    let own = runtime.join(format!("yuna-mcp-{}", yuna.child.id()));
    let own_lock = fs::File::open(own.join(LOCK_FILE)).expect("its lock file");
    assert!(
        matches!(own_lock.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "a live Yuna's lock is free"
    );
    assert_eq!(staging_folders(&runtime, "yuna-mcp-"), Vec::<String>::new());
    drop(held);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A folder that no living Yuna holds is swept when the next `yuna mcp` starts, in its runtime
/// folder and in its temporary one alike: one a crash left while it was made,
/// `.yuna-mcp-<pid>-<n>-starting` or `.yuna-mcp-homes-<pid>-<n>-starting`, with or without its
/// lock file, and one of a Yuna's name with no lock file. One whose own lock a living process
/// holds is kept, its lock file free or not: a folder still being made among them.
#[test]
fn folders_no_living_yuna_holds_are_swept_and_held_ones_kept() {
    use yuna::mcp::LOCK_FILE;
    let top = test_folder("swept");
    let runtime = top.join("runtime");
    let temp = top.join("tmp");
    // Pids above any Linux gives (`pid_max` is 2²² at most): none decides.
    let crashed_bare = [
        runtime.join(".yuna-mcp-999999999-1234-starting"),
        temp.join(".yuna-mcp-homes-999999999-1234-starting"),
    ];
    let crashed_with_lock_file = [
        runtime.join(".yuna-mcp-999999998-5678-starting"),
        temp.join(".yuna-mcp-homes-999999998-5678-starting"),
    ];
    let lockless = [
        runtime.join("yuna-mcp-999999997"),
        temp.join("yuna-mcp-homes-999999997"),
    ];
    let held_with_lock_file = [
        runtime.join("yuna-mcp-999999996"),
        temp.join("yuna-mcp-homes-999999996"),
    ];
    let held_while_made = [
        runtime.join(".yuna-mcp-999999995-4321-starting"),
        temp.join(".yuna-mcp-homes-999999995-4321-starting"),
    ];
    let every = || {
        crashed_bare
            .iter()
            .chain(&crashed_with_lock_file)
            .chain(&lockless)
            .chain(&held_with_lock_file)
            .chain(&held_while_made)
    };
    for folder in every() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder.join("logs"))
            .expect("a folder");
        fs::write(folder.join("logs/1.log"), "a log\n").expect("a log");
    }
    for folder in crashed_with_lock_file.iter().chain(&held_with_lock_file) {
        fs::write(folder.join(LOCK_FILE), "").expect("a lock file, its lock free");
    }
    // Each folder's own lock, as a living Yuna holds it.
    let holds: Vec<fs::File> = held_with_lock_file
        .iter()
        .chain(&held_while_made)
        .map(|folder| {
            let held = fs::File::open(folder).expect("the folder, open");
            held.try_lock().expect("its lock");
            held
        })
        .collect();

    let mut yuna = Yuna::start_in(top);
    for removed in crashed_bare
        .iter()
        .chain(&crashed_with_lock_file)
        .chain(&lockless)
    {
        assert!(
            !removed.exists(),
            "{} is left\n{}",
            removed.display(),
            yuna.log()
        );
    }
    for kept in held_with_lock_file.iter().chain(&held_while_made) {
        assert!(
            kept.join("logs/1.log").exists(),
            "{} is gone\n{}",
            kept.display(),
            yuna.log()
        );
    }
    drop(holds);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A live Yuna's folders are locked themselves, the programs' folder and the homes' alike, as
/// well as their lock files: another Yuna's sweep never takes them.
#[test]
fn a_live_yunas_folders_hold_their_own_locks() {
    let mut yuna = Yuna::start("own-locks");
    start_in_home(&mut yuna);
    for folder in [yuna.programs_folder(), yuna.homes_folder()] {
        let opened = fs::File::open(&folder).expect("the folder, open");
        assert!(
            matches!(opened.try_lock(), Err(fs::TryLockError::WouldBlock)),
            "{} is not locked",
            folder.display()
        );
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A seat's two buses start with its first program started with accessibility, never before; a
/// program started without gets the variables that keep its toolkit from looking for one, and
/// no session bus, and the tool says plainly there is none; one started with gets both buses'
/// addresses; with no application on the bus, a call answers at once; each seat's programs get
/// their own seat's buses alone.
/// The accessibility daemon killed, Yuna, the seat and its session bus go on, its socket is
/// removed, and the next program with accessibility starts another; the seat closed, both its
/// daemons are ended among its processes.
#[test]
fn a_seats_bus_starts_on_demand_is_its_own_and_ends_with_its_seat() {
    let mut yuna = Yuna::start("a11y-bus");
    let yuna_pid = yuna.child.id() as i32;
    let env = BTreeMap::new();
    let print = ["sh", "-c", "env; sleep 600"];
    let plain = yuna.start_program(SEAT, &print, &env, false);
    let plain_log = PathBuf::from(plain["log"].as_str().expect("a log"));
    assert_eq!(
        printed_variable(&plain_log, "NO_AT_BRIDGE").as_deref(),
        Some("1")
    );
    assert_eq!(
        printed_variable(&plain_log, "GTK_A11Y").as_deref(),
        Some("none")
    );
    assert_eq!(printed_variable(&plain_log, "AT_SPI_BUS_ADDRESS"), None);
    // No session bus: `disabled:` beside its seat's X display, nothing without one.
    let plain_session = printed_variable(&plain_log, "DBUS_SESSION_BUS_ADDRESS");
    let no_session = printed_variable(&plain_log, "DISPLAY").map(|_| "disabled:".to_owned());
    assert_eq!(plain_session, no_session);
    assert!(
        daemons_of(yuna_pid).is_empty(),
        "a bus before any accessible program"
    );
    let programs_folder = yuna.runtime_dir().join(format!("yuna-mcp-{yuna_pid}"));
    let folder = programs_folder.join("seat-2.a11y");
    let session_folder = programs_folder.join("seat-2.session");
    assert!(!folder.exists(), "{}", folder.display());
    assert!(!session_folder.exists(), "{}", session_folder.display());
    let none = yuna.call("accessibility", json!({"seat": SEAT}));
    assert_eq!(none["isError"], json!(true), "{none}");
    assert!(
        none["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("seat 2 has no accessibility bus")),
        "{none}"
    );

    let accessible = yuna.start_program(SEAT, &print, &env, true);
    let log = PathBuf::from(accessible["log"].as_str().expect("a log"));
    let address = printed_variable(&log, "AT_SPI_BUS_ADDRESS").expect("its seat's bus");
    assert_eq!(
        address,
        format!("unix:path={}", folder.join("bus").display())
    );
    let session_address =
        printed_variable(&log, "DBUS_SESSION_BUS_ADDRESS").expect("its seat's session bus");
    assert_eq!(
        session_address,
        format!("unix:path={}", session_folder.join("bus").display())
    );
    for (name, value) in yuna::mcp::ACCESSIBILITY_VARIABLES {
        assert_eq!(
            printed_variable(&log, name).as_deref(),
            Some(*value),
            "{name}"
        );
    }
    assert_eq!(printed_variable(&log, "NO_AT_BRIDGE"), None);
    let first = daemons_of(yuna_pid);
    assert_eq!(first.len(), 2, "{first:?}");
    let first_accessibility = bus_daemon(yuna_pid, SEAT, "a11y").expect("the accessibility bus");
    let session_daemon = bus_daemon(yuna_pid, SEAT, "session").expect("the session bus");
    assert!(folder.join("bus").exists());
    assert!(session_folder.join("bus").exists());
    // An empty name, which would match every node, is refused.
    let empty_name = yuna.call("accessibility", json!({"seat": SEAT, "name": ""}));
    assert_eq!(empty_name["isError"], json!(true), "{empty_name}");
    // A shell embeds no tree: the bus has no application, and a call says so at once.
    let began = Instant::now();
    let empty = yuna.accessible_nodes(json!({"seat": SEAT}));
    assert!(
        began.elapsed() < Duration::from_secs(1),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(
        (&empty["nodes"], &empty["apps"]),
        (&json!([]), &json!([])),
        "{empty}"
    );

    // Another seat's programs get its own buses, never seat 2's.
    let other = yuna.call("seat", json!({"action": "create"}));
    let other = other["json"]["seat"].as_u64().expect("a seat");
    let neighbour = yuna.start_program(other, &print, &env, true);
    let neighbour_log = PathBuf::from(neighbour["log"].as_str().expect("a log"));
    let neighbour_address = printed_variable(&neighbour_log, "AT_SPI_BUS_ADDRESS").expect("a bus");
    assert_ne!(neighbour_address, address);
    assert!(
        neighbour_address.ends_with(&format!("seat-{other}.a11y/bus")),
        "{neighbour_address}"
    );
    let neighbour_session =
        printed_variable(&neighbour_log, "DBUS_SESSION_BUS_ADDRESS").expect("a session bus");
    assert!(
        neighbour_session.ends_with(&format!("seat-{other}.session/bus")),
        "{neighbour_session}"
    );
    let neighbour_plain = yuna.start_program(other, &print, &env, false);
    let neighbour_plain_log = PathBuf::from(neighbour_plain["log"].as_str().expect("a log"));
    assert_eq!(
        printed_variable(&neighbour_plain_log, "AT_SPI_BUS_ADDRESS"),
        None
    );
    let neighbour_plain_text = fs::read_to_string(&neighbour_plain_log).unwrap_or_default();
    assert!(
        !neighbour_plain_text.contains("seat-2.a11y")
            && !neighbour_plain_text.contains("seat-2.session"),
        "seat 2's buses reached seat {other}'s program"
    );
    assert_eq!(daemons_of(yuna_pid).len(), 4);

    // The accessibility daemon killed: the seat and its session bus go on, its socket goes, and
    // the next program starts another, at the same address.
    kill_process(
        Pid::from_raw(first_accessibility).expect("a pid"),
        Signal::KILL,
    )
    .expect("SIGKILL is sent");
    wait_for("the dead bus's socket removed", || {
        (!folder.join("bus").exists()).then_some(())
    });
    let listed = yuna.call("seat", json!({"action": "list"}));
    assert_eq!(listed["json"]["seats"][0]["seat"], json!(SEAT), "{listed}");
    assert_eq!(bus_daemon(yuna_pid, SEAT, "session"), Some(session_daemon));
    let again = yuna.start_program(SEAT, &print, &env, true);
    let again_log = PathBuf::from(again["log"].as_str().expect("a log"));
    assert_eq!(
        printed_variable(&again_log, "AT_SPI_BUS_ADDRESS"),
        Some(address)
    );
    assert_eq!(
        printed_variable(&again_log, "DBUS_SESSION_BUS_ADDRESS"),
        Some(session_address)
    );
    let second_accessibility = wait_for("the new bus", || {
        bus_daemon(yuna_pid, SEAT, "a11y").filter(|pid| *pid != first_accessibility)
    });
    assert_eq!(bus_daemon(yuna_pid, SEAT, "session"), Some(session_daemon));
    assert_eq!(daemons_of(yuna_pid).len(), 4);
    assert!(folder.join("bus").exists());

    // The seat closed, both its daemons are ended among its processes; the other seat's run on.
    let others = [
        bus_daemon(yuna_pid, other, "a11y").expect("the other seat's accessibility bus"),
        bus_daemon(yuna_pid, other, "session").expect("the other seat's session bus"),
    ];
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    let ended = closed["json"]["ended"].clone();
    for daemon in [second_accessibility, session_daemon] {
        assert!(
            ended
                .as_array()
                .is_some_and(|ended| ended.contains(&json!(daemon))),
            "no daemon {daemon} among {ended}"
        );
        assert!(!alive(daemon));
    }
    assert!(!folder.exists(), "{}", folder.display());
    assert!(!session_folder.exists(), "{}", session_folder.display());
    assert_eq!(daemons_of(yuna_pid).len(), 2);
    // The other seat's daemons end with Yuna: by their pids, since one that outlived Yuna would
    // have another parent.
    for daemon in others {
        assert!(alive(daemon));
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    wait_for("the other seat's daemons' end", || {
        others.iter().all(|daemon| !alive(*daemon)).then_some(())
    });
}

/// A program started with accessibility asks its seat's session bus, with `dbus-send`, whether
/// accessibility is on and where the accessibility bus is: `true`, and the address it was given.
/// One started without has no session bus: the same questions fail.
#[test]
fn a_program_asks_its_session_bus_whether_accessibility_is_on() {
    let mut yuna = Yuna::start("a11y-session");
    let env = pinned_environment(&yuna, &[]);
    let sh = in_path("sh").display().to_string();
    let ask = "env; \
        dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
          org.freedesktop.DBus.Properties.Get string:org.a11y.Status string:IsEnabled; \
        echo enabled_status=$?; \
        dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
          org.a11y.Bus.GetAddress; \
        echo address_status=$?; \
        sleep 600";
    let asked = |yuna: &mut Yuna, accessibility: bool| -> (String, String) {
        let program = yuna.start_program(SEAT, &[&sh, "-c", ask], &env, accessibility);
        let log = PathBuf::from(program["log"].as_str().expect("a log"));
        let output = wait_for("the questions' answers", || {
            let output = fs::read_to_string(&log).ok()?;
            output.contains("address_status=").then_some(output)
        });
        let address = printed_variable(&log, "AT_SPI_BUS_ADDRESS").unwrap_or_default();
        (output, address)
    };

    let (output, address) = asked(&mut yuna, true);
    assert!(output.contains("enabled_status=0"), "{output}");
    assert!(output.contains("address_status=0"), "{output}");
    assert!(output.contains("boolean true"), "{output}");
    assert!(!address.is_empty(), "{output}");
    assert!(
        output.contains(&format!("string \"{address}\"")),
        "{address}: {output}"
    );

    let (output, _) = asked(&mut yuna, false);
    assert!(!output.contains("enabled_status=0"), "{output}");
    assert!(!output.contains("address_status=0"), "{output}");
    assert!(!output.contains("boolean true"), "{output}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The accessibility bus's daemon killed under a running GTK 4 program started with
/// accessibility: the program runs on, since its session bus, which GLib would end it with, is
/// another daemon, which stays the same process. The next program started with accessibility, Qt's
/// here, since a second GTK 4 demo would hand over to the first, starts a new accessibility bus,
/// and its tree is read there. The GTK 4 program does not join the new bus, and is said to need
/// starting again.
#[test]
fn a_dead_accessibility_bus_leaves_its_programs_running_and_starts_again() {
    let mut yuna = Yuna::start("a11y-restart");
    let yuna_pid = yuna.child.id() as i32;
    let env = pinned_environment(&yuna, &gtk_variables());
    let demo = yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &env, true);
    let demo_pid = demo["pid"].as_i64().expect("a pid") as i32;
    yuna.accessible_nodes(json!({
        "seat": SEAT, "pid": demo_pid, "role": "button", "name": "message dialog",
        "wait_ms": 40_000
    }));
    let accessibility = bus_daemon(yuna_pid, SEAT, "a11y").expect("the accessibility bus");
    let session = bus_daemon(yuna_pid, SEAT, "session").expect("the session bus");
    let socket = yuna
        .runtime_dir()
        .join(format!("yuna-mcp-{yuna_pid}"))
        .join("seat-2.a11y/bus");
    kill_process(Pid::from_raw(accessibility).expect("a pid"), Signal::KILL)
        .expect("SIGKILL is sent");
    wait_for("the dead bus's socket removed", || {
        (!socket.exists()).then_some(())
    });

    let qt_env = pinned_environment(&yuna, &qt_variables("wayland"));
    let scene = accessible_scene();
    let qml = yuna.start_program(SEAT, &["qml", &scene], &qt_env, true);
    let found = yuna.accessible_nodes(json!({
        "seat": SEAT, "pid": qml["pid"], "role": "button", "name": "Press me", "wait_ms": 40_000
    }));
    assert_eq!(found["nodes"][0]["app"], qml["pid"], "{found}");
    let again = bus_daemon(yuna_pid, SEAT, "a11y").expect("a new accessibility bus");
    assert_ne!(again, accessibility);
    assert_eq!(bus_daemon(yuna_pid, SEAT, "session"), Some(session));
    assert!(
        alive(demo_pid),
        "the GTK 4 demo ended with its accessibility bus"
    );
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    let demo_listed = listed["json"]["programs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|program| program["id"] == demo["id"])
        .cloned()
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(demo_listed["state"], json!("running"), "{demo_listed}");
    // The program started before the bus ended does not join the new one, and is told so.
    let earlier = yuna.call(
        "accessibility",
        json!({"seat": SEAT, "pid": demo_pid, "role": "button", "name": "message dialog",
               "wait_ms": 3_000}),
    );
    assert_eq!(earlier["isError"], json!(true), "{earlier}");
    assert!(
        earlier["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("stays off the new one: start it again")),
        "{earlier}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A program that stops answering, stopped by SIGSTOP, costs a call its deadline and no more, is
/// told as such, and never keeps another program's tree from being read. The calls it still owes
/// then stay its own: a later call does not wait for it, and says it is not answering
/// (ADR-0190).
#[test]
fn a_program_that_stops_answering_costs_its_deadline_alone() {
    let mut yuna = Yuna::start("a11y-stopped");
    let env = pinned_environment(&yuna, &gtk_variables());
    let demo = yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &env, true);
    let qt_env = pinned_environment(&yuna, &qt_variables("wayland"));
    let scene = accessible_scene();
    let qml = yuna.start_program(SEAT, &["qml", &scene], &qt_env, true);
    for (program, name) in [(&demo, "message dialog"), (&qml, "Press me")] {
        yuna.accessible_nodes(json!({
            "seat": SEAT, "pid": program["pid"], "name": name, "wait_ms": 40_000
        }));
    }
    let stopped = Pid::from_raw(demo["pid"].as_i64().expect("a pid") as i32).expect("a pid");
    kill_process(stopped, Signal::STOP).expect("SIGSTOP is sent");
    // Qt's own walk must end within its deadline too, which a loaded machine may keep it from:
    // an attempt in which Qt did not answer in time is made again, up to three, each one checked
    // whole. The first waits the stopped program's deadline; the later ones do not, since it
    // still owes the first one's calls. Before a later one, Qt is waited for until it answers
    // again: cut at its deadline, it owes calls too, and is not asked until it answers them.
    let mut attempts = 0;
    let found = loop {
        attempts += 1;
        if attempts > 1 {
            yuna.accessible_nodes(json!({
                "seat": SEAT, "pid": qml["pid"], "name": "Press me", "wait_ms": 40_000
            }));
        }
        let began = Instant::now();
        let found = yuna.accessible_nodes(json!({"seat": SEAT, "role": "button"}));
        let took = began.elapsed();
        eprintln!(
            "attempt {attempts}: the call with a stopped program took {} ms",
            took.as_millis()
        );
        let status_of = |pid: &Value| {
            found["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|app| &app["pid"] == pid)
                .map(|app| app["status"].clone())
                .unwrap_or_else(|| panic!("no application {pid} in {found}"))
        };
        if attempts == 1 {
            assert!(
                took >= yuna::mcp::APP_DEADLINE
                    && took < yuna::mcp::APP_DEADLINE + Duration::from_secs(2),
                "{took:?}"
            );
            assert_eq!(
                status_of(&demo["pid"]),
                json!("no answer within 3 s"),
                "{found}"
            );
        } else {
            assert!(
                took < yuna::mcp::APP_DEADLINE + Duration::from_secs(2),
                "{took:?}"
            );
            assert!(
                status_of(&demo["pid"])
                    .as_str()
                    .is_some_and(|status| status.starts_with("not answering: ")),
                "{found}"
            );
        }
        if status_of(&qml["pid"]) == json!("complete") || attempts == 3 {
            assert_eq!(status_of(&qml["pid"]), json!("complete"), "{found}");
            break found;
        }
    };
    kill_process(stopped, Signal::CONT).expect("SIGCONT is sent");
    assert!(
        found["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|node| node["name"] == json!("Press me"))),
        "{found}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The status `found`, an `accessibility` result, gives the application of process `pid`.
fn app_status(found: &Value, pid: &Value) -> String {
    found["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|app| &app["pid"] == pid)
        .and_then(|app| app["status"].as_str())
        .unwrap_or_else(|| panic!("no application {pid} in {found}"))
        .to_owned()
}

/// Two programs started with accessibility, then stopped by SIGSTOP, beside one that runs. A
/// first call waits the stopped ones' deadline; a later one, with their calls still waiting,
/// asks them nothing, says they are not answering, finds the running one's button, and answers
/// within the deadline. Continued by SIGCONT, they answer what they owe, and are read
/// again (ADR-0190). Qt's QML runner, which exports its tree before the registry answers it.
#[test]
fn programs_that_stop_answering_are_skipped_until_they_answer() {
    let mut yuna = Yuna::start("a11y-not-answering");
    let env = pinned_environment(&yuna, &qt_variables("wayland"));
    let scene = accessible_scene();
    let programs: Vec<Value> = (0..3)
        .map(|_| yuna.start_program(SEAT, &["qml", &scene], &env, true))
        .collect();
    for program in &programs {
        yuna.accessible_nodes(json!({
            "seat": SEAT, "pid": program["pid"], "role": "button", "name": "Press me",
            "wait_ms": 40_000
        }));
    }
    let (stopped, live) = (&programs[..2], &programs[2]);
    let pid_of = |program: &Value| {
        Pid::from_raw(program["pid"].as_i64().expect("a pid") as i32).expect("a pid")
    };
    for program in stopped {
        kill_process(pid_of(program), Signal::STOP).expect("SIGSTOP is sent");
    }
    let find = |yuna: &mut Yuna| {
        let began = Instant::now();
        let found = yuna.accessible_nodes(json!({
            "seat": SEAT, "role": "button", "name": "Press me"
        }));
        (found, began.elapsed())
    };
    let (first, took) = find(&mut yuna);
    eprintln!("the first call took {} ms", took.as_millis());
    assert!(took >= yuna::mcp::APP_DEADLINE, "{took:?}");
    for program in stopped {
        assert_eq!(
            app_status(&first, &program["pid"]),
            "no answer within 3 s",
            "{first}"
        );
    }
    // The running program must answer within its deadline too, which a loaded machine may keep
    // it from; cut, it owes calls and is not asked until it answers them. So it is waited for
    // until it answers before each later call, and a call it missed is made again, up to three.
    let mut attempts = 0;
    let (second, took) = loop {
        attempts += 1;
        yuna.accessible_nodes(json!({
            "seat": SEAT, "pid": live["pid"], "name": "Press me", "wait_ms": 40_000
        }));
        let (found, took) = find(&mut yuna);
        if app_status(&found, &live["pid"]) == "complete" || attempts == 3 {
            break (found, took);
        }
    };
    eprintln!("the second call took {} ms: {second}", took.as_millis());
    assert_eq!(app_status(&second, &live["pid"]), "complete", "{second}");
    assert!(
        second["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|node| node["app"] == live["pid"])),
        "{second}"
    );
    assert!(took < yuna::mcp::APP_DEADLINE, "{took:?}");
    for program in stopped {
        let status = app_status(&second, &program["pid"]);
        assert!(status.starts_with("not answering: "), "{second}");
    }

    for program in stopped {
        kill_process(pid_of(program), Signal::CONT).expect("SIGCONT is sent");
    }
    for program in stopped {
        let found = yuna.accessible_nodes(json!({
            "seat": SEAT, "pid": program["pid"], "role": "button", "name": "Press me",
            "wait_ms": 30_000
        }));
        assert_eq!(found["nodes"][0]["app"], program["pid"], "{found}");
        assert_eq!(app_status(&found, &program["pid"]), "complete", "{found}");
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The context switches of every thread of process `pid`, voluntary and not. Panics when no
/// thread could be read, the process gone or `schedstat` missing: a reading of none would make
/// any two readings equal.
fn context_switches(pid: i32) -> u64 {
    let pid = u32::try_from(pid).expect("a process id");
    let threads = Proc::system().threads(pid);
    assert!(!threads.is_empty(), "the threads of process {pid}");
    threads
        .iter()
        .map(|thread| thread.voluntary + thread.involuntary)
        .sum()
}

/// How long the rest is measured: 30 s.
const ACCESSIBLE_REST: Duration = Duration::from_secs(30);

/// How long after a walk's answer the rest is counted from: the walk's last replies read, and
/// nothing more to come. Neither bus has a reply timeout, whose timer dbus-daemon left armed once
/// the replies came, to fire once up to 5 s later (dbus 1.16.4, `bus/expirelist.c`): no wait for
/// that is needed any more (ADR-0190).
const SETTLED: Duration = Duration::from_secs(1);

/// At rest, once trees were read, nothing runs in Yuna or in either of the seat's buses: with
/// GTK 4's demo, GTK 3's on Wayland and Qt's QML runner started with accessibility and one walk
/// of all three answered, from 1 s after that answer and over 30 s, neither Yuna's threads nor
/// either daemon's switch context once. A count, not a time (ADR-0190): the programs' own wakes
/// are not counted.
#[test]
fn yuna_and_the_bus_rest_once_a_tree_is_read() {
    let mut yuna = Yuna::start("a11y-rest");
    let yuna_pid = yuna.child.id() as i32;
    let gtk4_env = pinned_environment(&yuna, &gtk_variables());
    let gtk3_env = pinned_environment(&yuna, &[("GDK_BACKEND", "wayland".to_owned())]);
    let qt_env = pinned_environment(&yuna, &qt_variables("wayland"));
    let scene = accessible_scene();
    let programs = vec![
        (
            yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &gtk4_env, true),
            "message dialog",
        ),
        (
            yuna.start_program(SEAT, &["gtk3-demo", "--run=dialog"], &gtk3_env, true),
            "message dialog",
        ),
        (
            yuna.start_program(SEAT, &["qml", &scene], &qt_env, true),
            "Press me",
        ),
    ];
    assert_the_buses_rest(&mut yuna, yuna_pid, &programs);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Waits until each of `programs`, started with accessibility on [`SEAT`] with the name of a
/// button each, is read, walks the seat once, and asserts the rest budget (ADR-0190): from
/// `SETTLED` after the walk's answer and for `ACCESSIBLE_REST`, Yuna, `yuna_pid`, and both of the
/// seat's bus daemons switch context 0 times.
fn assert_the_buses_rest(yuna: &mut Yuna, yuna_pid: i32, programs: &[(Value, &str)]) -> Value {
    for (program, name) in programs {
        yuna.accessible_nodes(json!({
            "seat": SEAT, "pid": program["pid"], "role": "button", "name": name,
            "wait_ms": 40_000
        }));
    }
    let found = yuna.accessible_nodes(json!({"seat": SEAT, "role": "button"}));
    let answered = Instant::now();
    let visited: u64 = found["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|app| app["nodes_visited"].as_u64())
        .sum();
    for (program, _) in programs {
        assert_eq!(app_status(&found, &program["pid"]), "complete", "{found}");
    }
    let daemons = [
        (
            "the accessibility bus",
            bus_daemon(yuna_pid, SEAT, "a11y").expect("the accessibility bus"),
        ),
        (
            "the session bus",
            bus_daemon(yuna_pid, SEAT, "session").expect("the session bus"),
        ),
    ];
    let processes = [("Yuna", yuna_pid), daemons[0], daemons[1]];
    std::thread::sleep(SETTLED.saturating_sub(answered.elapsed()));
    let before: Vec<u64> = processes
        .iter()
        .map(|(_, pid)| context_switches(*pid))
        .collect();
    std::thread::sleep(ACCESSIBLE_REST);
    let after: Vec<u64> = processes
        .iter()
        .map(|(_, pid)| context_switches(*pid))
        .collect();
    for (index, (name, _)) in processes.iter().enumerate() {
        eprintln!(
            "over {} s at rest from {} s after a walk of {visited} nodes: {name} {} context \
             switches ({} -> {})",
            ACCESSIBLE_REST.as_secs(),
            SETTLED.as_secs(),
            after[index] - before[index],
            before[index],
            after[index]
        );
    }
    for (index, (name, _)) in processes.iter().enumerate() {
        assert_eq!(after[index], before[index], "{name} woke at rest");
    }
    found
}

/// A variable of the accessibility shell, which must be set. Chromium and egui are in the shell
/// `.#accessibility` alone, which names them through `YUNA_CHROMIUM`, `YUNA_HELLO_EGUI` and
/// `YUNA_HELLO_EGUI_LIBS` (ADR-0192): their stories are `#[ignore]` in `scripts/check.sh`, and
/// the accessibility job runs them.
fn accessibility_variable(name: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{name} is not set: run in `nix develop .#accessibility`"))
}

/// The page of Chromium's stories: a button named "Press me", at (200, 180) in its page,
/// 240 × 80, which becomes "Pressed" when pressed.
const CHROMIUM_PAGE: &str = "data:text/html,<body style='margin:0'><button \
    style='position:absolute;left:200px;top:180px;width:240px;height:80px' \
    onclick=\"this.textContent='Pressed'\">Press me</button></body>";

/// Chromium's command on `platform`, `wayland` or `x11`, showing `page` in a browser window,
/// with a profile of its own in `yuna`'s folder, one a seat: without `--force-renderer-accessibility`, so
/// that Yuna wakes its web content (ADR-0196); without its sandbox, which a seat's namespace
/// refuses; drawing on the CPU.
fn chromium_command(yuna: &Yuna, seat: u64, platform: &str, page: &str) -> Vec<String> {
    let profile = yuna.folder.join(format!("chromium-{platform}-{seat}"));
    vec![
        accessibility_variable("YUNA_CHROMIUM"),
        format!("--ozone-platform={platform}"),
        "--no-sandbox".to_owned(),
        "--no-first-run".to_owned(),
        "--disable-gpu".to_owned(),
        "--password-store=basic".to_owned(),
        "--disable-extensions".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        page.to_owned(),
    ]
}

/// Starts egui's hello world on `seat` with accessibility, on Wayland.
fn start_egui(yuna: &mut Yuna, seat: u64) -> Value {
    let program = accessibility_variable("YUNA_HELLO_EGUI");
    let libraries = accessibility_variable("YUNA_HELLO_EGUI_LIBS");
    let env = pinned_environment(yuna, &[("LD_LIBRARY_PATH", libraries)]);
    yuna.start_program(seat, &[&program], &env, true)
}

/// Chromium's page button is clicked right at scales 1 and 1.5 through `platform` (ADR-0196,
/// ADR-0195): started with accessibility alone, its web content is woken by Yuna, its button
/// found by name, clicked at its rectangle's centre, and read again as "Pressed". On Wayland its
/// browser window counts from its surface, past its 10-unit border, and its page in device
/// pixels; on X11 all of it in X11 pixels.
fn chromiums_button_is_clicked_right(platform: &str) {
    let mut yuna = Yuna::start(&format!("a11y-chromium-{platform}"));
    let env = pinned_environment(&yuna, &[]);
    for seat in seats_at_one_and_one_and_a_half(&mut yuna) {
        let command = chromium_command(&yuna, seat, platform, CHROMIUM_PAGE);
        let command: Vec<&str> = command.iter().map(String::as_str).collect();
        let chromium = yuna.start_program(seat, &command, &env, true);
        let found = yuna.accessible_nodes(json!({
            "seat": seat, "pid": chromium["pid"], "role": "button", "name": "Press me",
            "wait_ms": 45_000
        }));
        let button = click_first_node(&mut yuna, seat, &found, "Chromium's button");
        eprintln!("Chromium's button on {platform}, seat {seat}: {button}");
        let pressed = yuna.accessible_nodes(json!({
            "seat": seat, "pid": chromium["pid"], "role": "button", "name": "Pressed",
            "wait_ms": 30_000
        }));
        assert_eq!(pressed["nodes"][0]["name"], json!("Pressed"), "{pressed}");
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn chromiums_button_is_clicked_right_on_wayland() {
    chromiums_button_is_clicked_right("wayland");
}

#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn chromiums_button_is_clicked_right_on_x11() {
    chromiums_button_is_clicked_right("x11");
}

/// Chromium's web content is woken for the whole program (ADR-0196): a second window, opened by
/// a second `chromium` on the same profile, which hands its page to the first process and exits,
/// has its page's button read with no wake of its own.
#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn chromiums_second_window_is_read_too() {
    let mut yuna = Yuna::start("a11y-chromium-second-window");
    let env = pinned_environment(&yuna, &[]);
    let command = chromium_command(&yuna, SEAT, "wayland", CHROMIUM_PAGE);
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let chromium = yuna.start_program(SEAT, &command, &env, true);
    yuna.accessible_nodes(json!({
        "seat": SEAT, "pid": chromium["pid"], "role": "button", "name": "Press me",
        "wait_ms": 45_000
    }));
    let second_page = CHROMIUM_PAGE.replace("Press me", "Second page");
    let second = chromium_command(&yuna, SEAT, "wayland", &second_page);
    let second: Vec<&str> = second.iter().map(String::as_str).collect();
    yuna.start_program(SEAT, &second, &env, true);
    let found = yuna.accessible_nodes(json!({
        "seat": SEAT, "pid": chromium["pid"], "role": "button", "name": "Second page",
        "wait_ms": 25_000
    }));
    assert_eq!(found["nodes"][0]["name"], json!("Second page"), "{found}");
    assert!(found["nodes"][0]["rect"].is_object(), "{found}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// egui's button is clicked right at scales 1 and 1.5 (ADR-0195): its hello world, started with
/// accessibility, has its "Let's Go!" button read, AccessKit counting in device pixels; clicked
/// at its rectangle's centre, the program prints "Clicked!".
#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn egui_s_button_is_clicked_right() {
    let mut yuna = Yuna::start("a11y-egui");
    for seat in seats_at_one_and_one_and_a_half(&mut yuna) {
        let egui = start_egui(&mut yuna, seat);
        let found = yuna.accessible_nodes(json!({
            "seat": seat, "pid": egui["pid"], "role": "button", "name": "Let's Go!",
            "wait_ms": 30_000
        }));
        let button = click_first_node(&mut yuna, seat, &found, "egui's button");
        eprintln!("egui's button on seat {seat}: {button}");
        let log = PathBuf::from(egui["log"].as_str().expect("a log"));
        wait_for("egui's click", || {
            fs::read_to_string(&log)
                .ok()?
                .contains("Clicked!")
                .then_some(())
        });
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A page of 9,000 buttons, near a walk's 10,000 nodes, loses none of its replies
/// ([debt](../../../docs/debt.md#accessibility)): its walks are cut at its application's
/// deadline, 3 s, the calls still in flight left stuck; Chromium answers them, so that a later
/// walk asks it again, never saying it not answering for good. Three times over.
#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn a_wide_chromium_page_loses_no_reply() {
    let mut yuna = Yuna::start("a11y-chromium-wide");
    let env = pinned_environment(&yuna, &[]);
    let page = "data:text/html,<body><script>for (let i = 0; i < 9000; i++) { \
        const b = document.createElement('button'); b.textContent = 'Button ' + i; \
        document.body.appendChild(b); }</script></body>";
    let command = chromium_command(&yuna, SEAT, "wayland", page);
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let chromium = yuna.start_program(SEAT, &command, &env, true);
    // Asks until `done` holds of a walk's result, for 2 min at most: a loaded machine keeps
    // Chromium busy with a page this wide.
    let mut walk_until = |what: &str, done: &dyn Fn(&Value) -> bool| -> Value {
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            // Not on the bus while it starts: an error, and asked again.
            let found = yuna.call(
                "accessibility",
                json!({"seat": SEAT, "pid": chromium["pid"], "name": "Button 8999"}),
            )["json"]
                .clone();
            if found["apps"][0].is_object() && done(&found) {
                return found;
            }
            assert!(Instant::now() < until, "{what} never came: {found}");
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    let pid = chromium["pid"].clone();
    // The page's tree read whole, or a walk cut at its deadline, calls left stuck.
    walk_until("a walk of the whole page, or one cut", &|found| {
        found["apps"][0]["nodes_visited"].as_u64() > Some(9000)
            || app_status(found, &pid).starts_with("no answer within")
    });
    for round in 0..3 {
        // Asked again, its stuck calls answered: walked, whole or cut at its deadline.
        let found = walk_until("a walk that asks Chromium again", &|found| {
            let status = app_status(found, &pid);
            status == "complete" || status.starts_with("no answer within")
        });
        eprintln!("round {round}: {}", found["apps"]);
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The rest budget with every toolkit on the buses and a program that owes calls (ADR-0190):
/// GTK 4, GTK 3, Qt, egui and Chromium started with accessibility and read, then a second Qt
/// program read and stopped (`spawn freeze`), so that the walk the rest is counted after leaves
/// calls waiting on it, stuck. AccessKit sends its tree's changes with no listener asked, and
/// Chromium's bridge holds three connections: neither must leave Yuna or a daemon awake once
/// still, nor must the stopped program's calls.
#[test]
#[ignore = "Chromium and egui run in the accessibility job"]
fn yuna_and_the_buses_rest_with_chromium_egui_and_a_stopped_program() {
    let mut yuna = Yuna::start("a11y-rest-every-toolkit");
    let yuna_pid = yuna.child.id() as i32;
    let gtk4_env = pinned_environment(&yuna, &gtk_variables());
    let gtk3_env = pinned_environment(&yuna, &[("GDK_BACKEND", "wayland".to_owned())]);
    let qt_env = pinned_environment(&yuna, &qt_variables("wayland"));
    let plain_env = pinned_environment(&yuna, &[]);
    let scene = accessible_scene();
    let chromium = chromium_command(&yuna, SEAT, "wayland", CHROMIUM_PAGE);
    let chromium: Vec<&str> = chromium.iter().map(String::as_str).collect();
    let stopped = yuna.start_program(SEAT, &["qml", &scene], &qt_env, true);
    yuna.accessible_nodes(json!({
        "seat": SEAT, "pid": stopped["pid"], "role": "button", "name": "Press me",
        "wait_ms": 40_000
    }));
    let frozen = yuna.call(
        "spawn",
        json!({"action": "freeze", "seat": SEAT, "program": stopped["id"]}),
    );
    assert_eq!(
        frozen["json"]["program"]["run_percent"],
        json!(0),
        "{frozen}"
    );
    let programs = vec![
        (
            yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &gtk4_env, true),
            "message dialog",
        ),
        (
            yuna.start_program(SEAT, &["gtk3-demo", "--run=dialog"], &gtk3_env, true),
            "message dialog",
        ),
        (
            yuna.start_program(SEAT, &["qml", &scene], &qt_env, true),
            "Press me",
        ),
        (start_egui(&mut yuna, SEAT), "Let's Go!"),
        (
            yuna.start_program(SEAT, &chromium, &plain_env, true),
            "Press me",
        ),
    ];
    let found = assert_the_buses_rest(&mut yuna, yuna_pid, &programs);
    let status = app_status(&found, &stopped["pid"]);
    assert!(
        status.starts_with("no answer within") || status.starts_with("not answering"),
        "the stopped program: {status}\n{found}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A daemon that never prints its address, named by `YUNA_DBUS_DAEMON`, is ended at the start's
/// limit, 5 s, and the program that waited for it is told so; what it wrote, 2 MiB, is kept in its
/// log as a program's output is, its first 256 KiB and its newest 1 MiB; a name that is no
/// executable file is refused at once.
/// Yuna and its seat go on.
#[test]
fn a_bus_that_never_starts_fails_its_program_at_the_limit() {
    let scripts = fresh_folder("fake-daemon");
    let silent = scripts.join("dbus-daemon");
    fs::write(
        &silent,
        format!(
            "#!{}\nhead -c 2097152 /dev/zero\nexec sleep 600\n",
            in_path("sh").display()
        ),
    )
    .expect("a script");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&silent, fs::Permissions::from_mode(0o755)).expect("executable");
    let print = ["sh", "-c", "sleep 600"];
    let env: BTreeMap<String, String> = BTreeMap::new();

    let silent_path = silent.display().to_string();
    let mut yuna = Yuna::launch(
        "a11y-silent",
        None,
        &[("YUNA_DBUS_DAEMON", silent_path.as_str())],
    );
    yuna.call("seat", json!({"action": "create"}));
    let began = Instant::now();
    let refused = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": print, "env": env, "accessibility": true}),
    );
    let took = began.elapsed();
    let text = refused["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(text.contains("was not ready in 5 s"), "{text}");
    assert!(
        took >= Duration::from_secs(5) && took < Duration::from_secs(8),
        "{took:?}"
    );
    let listed = yuna.call("seat", json!({"action": "list"}));
    assert_eq!(listed["json"]["seats"][0]["seat"], json!(SEAT), "{listed}");
    let log = yuna
        .runtime_dir()
        .join(format!("yuna-mcp-{}", yuna.child.id()))
        .join("seat-2.a11y/bus.log");
    let kept = wait_for("the daemon's log", || {
        let size = fs::metadata(&log).ok()?.len();
        (size == yuna::mcp::LOG_HEAD + yuna::mcp::LOG_TAIL).then_some(size)
    });
    assert_eq!(kept, (256 << 10) + (1 << 20));
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());

    let mut yuna = Yuna::launch(
        "a11y-nowhere",
        None,
        &[("YUNA_DBUS_DAEMON", "/nonexistent/dbus-daemon")],
    );
    yuna.call("seat", json!({"action": "create"}));
    let refused = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": print, "env": env, "accessibility": true}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("not an absolute path to an executable file")),
        "{refused}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    let _ = fs::remove_dir_all(&scripts);
}

/// The windows of seat [`SEAT`], as `windows` lists them.
fn windows_of(yuna: &mut Yuna) -> Vec<Value> {
    let listed = yuna.call("windows", json!({"seat": SEAT}));
    assert_eq!(listed["isError"], json!(false), "{listed}");
    listed["json"]["windows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Whether `rect`, as `windows` gives it, lies inside `output`, as `outputs` gives it.
fn rect_inside(rect: &Value, output: &Value) -> bool {
    let (Some(x), Some(y), Some(width), Some(height)) = (
        rect["x"].as_f64(),
        rect["y"].as_f64(),
        rect["width"].as_f64(),
        rect["height"].as_f64(),
    ) else {
        return false;
    };
    let area = &output["logical"];
    let (Some(left), Some(top), Some(across), Some(down)) = (
        area["x"].as_f64(),
        area["y"].as_f64(),
        area["width"].as_f64(),
        area["height"].as_f64(),
    ) else {
        return false;
    };
    width > 0.0
        && height > 0.0
        && x >= left
        && y >= top
        && x + width <= left + across
        && y + height <= top + down
}

/// M1.11's done-when, as an agent lives it, in one `yuna mcp`, every step a tool call and
/// nothing read outside MCP's replies: the agent finds a program's protocol error and its log; it
/// finds a GTK 4 button by its name and presses it at its centre; and it checks a window across
/// an output unplugged, which `events` tells and `windows` and `capture` confirm; then it closes
/// its seat, and the call lists what it ended.
#[test]
fn an_agent_lives_m1_11s_done_when_through_mcp_alone() {
    let mut yuna = Yuna::start_without_seat("done-when");
    let created = yuna.call(
        "seat",
        json!({"action": "create", "width": 1280, "height": 720, "rate": 60, "scale": 1}),
    );
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let second = yuna.call(
        "outputs",
        json!({"action": "create", "seat": SEAT, "width": 1280, "height": 720, "rate": 60,
               "scale": 1}),
    );
    assert_eq!(second["isError"], json!(false), "{second}");
    let second = second["json"]["output"]["id"].clone();
    let listed = yuna.call("outputs", json!({"action": "list", "seat": SEAT}));
    let outputs = listed["json"]["outputs"].clone();
    assert_eq!(outputs.as_array().map(Vec::len), Some(2), "{listed}");
    let first = outputs[0].clone();
    assert_ne!(first["id"], second, "{listed}");
    let second_output = outputs[1].clone();
    assert_eq!(second_output["id"], second, "{listed}");

    // A protocol error: told with its interface, code and message, kept on the program, and the
    // program's own log read.
    let start = events(&mut yuna, json!({"seat": SEAT}))["next"].clone();
    let broken = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["python3", "-I", "-c", ROLE_TWICE]}),
    );
    let broken_id = program_id(&broken);
    let told = events(
        &mut yuna,
        json!({"seat": SEAT, "after": start, "kinds": ["client_left"], "wait_ms": 20_000}),
    );
    let left = &told["events"][0];
    assert_eq!(left["reason"], json!("protocol_error"), "{told}");
    assert_eq!(left["program"], json!(broken_id), "{told}");
    assert_eq!(
        left["error"]["interface"],
        json!("wl_subcompositor"),
        "{told}"
    );
    // `wl_subcompositor.error.bad_surface`.
    assert_eq!(left["error"]["code"], json!(0), "{told}");
    assert!(
        left["error"]["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "{told}"
    );
    assert_eq!(
        program(&mut yuna, 0)["protocol_error"],
        left["error"],
        "{told}"
    );
    let log = wait_for("the broken program's log", || {
        let read = yuna.call(
            "spawn",
            json!({"action": "log", "seat": SEAT, "program": broken_id}),
        );
        assert_eq!(read["isError"], json!(false), "{read}");
        read["json"]["text"]
            .as_str()
            .filter(|text| text.contains("closed"))
            .map(str::to_owned)
    });
    assert_eq!(log, "closed\n");

    // A button, found by its name and pressed at its rectangle's centre; the dialog it opens is
    // read back, then closed by its own button.
    let env = pinned_environment(&yuna, &gtk_variables());
    let sleeper = yuna.start_program(SEAT, &["sleep", "600"], &env, false);
    let demo = yuna.start_program(SEAT, &["gtk4-demo", "--run=dialog"], &env, true);
    let found = yuna.accessible_nodes(json!({
        "seat": SEAT, "role": "button", "name": "message dialog", "wait_ms": 40_000
    }));
    let (button, x, y) = first_node_centre(&found, "the Message Dialog button");
    assert_eq!(button["app"], demo["pid"], "{found}");
    let window = button["window"].clone();
    let windows_before = windows_of(&mut yuna).len();
    let clicked = yuna.call(
        "pointer",
        json!({"action": "click", "seat": SEAT, "x": x, "y": y, "output": button["output"]}),
    );
    assert_eq!(clicked["json"]["pointer"]["window"], window, "{clicked}");
    let dialog = yuna.accessible_nodes(json!({
        "seat": SEAT, "name": "Test message", "wait_ms": 30_000
    }));
    assert!(
        !dialog["nodes"].as_array().is_none_or(Vec::is_empty),
        "{dialog}"
    );
    wait_for("the dialog's window", || {
        (windows_of(&mut yuna).len() > windows_before).then_some(())
    });
    let cancel = yuna.accessible_nodes(json!({
        "seat": SEAT, "role": "button", "name": "cancel", "wait_ms": 30_000
    }));
    let (cancel_button, x, y) = first_node_centre(&cancel, "the dialog's Cancel button");
    yuna.call(
        "pointer",
        json!({"action": "click", "seat": SEAT, "x": x, "y": y, "output": cancel_button["output"]}),
    );
    wait_for("the dialog's end", || {
        (windows_of(&mut yuna).len() == windows_before).then_some(())
    });

    // The window, moved to the second output, then that output unplugged.
    let window_id = window.as_u64().expect("a window id");
    let away = yuna.call(
        "workspaces",
        json!({"action": "create", "seat": SEAT, "name": "away", "output": second}),
    );
    assert_eq!(away["isError"], json!(false), "{away}");
    let moved = yuna.call(
        "workspaces",
        json!({"action": "move_window", "seat": SEAT, "window": window, "workspace": "away"}),
    );
    assert_eq!(moved["isError"], json!(false), "{moved}");
    let shown = yuna.call(
        "workspaces",
        json!({"action": "focus", "seat": SEAT, "name": "away"}),
    );
    assert_eq!(shown["isError"], json!(false), "{shown}");
    let on_second = wait_for("the window on the second output", || {
        let window = windows_of(&mut yuna)
            .into_iter()
            .find(|candidate| candidate["id"] == json!(window_id))?;
        (window["output"] == second && window["rect"].is_object()).then_some(window)
    });
    assert!(
        rect_inside(&on_second["rect"], &second_output),
        "{on_second}"
    );

    let before_unplug = events(&mut yuna, json!({"seat": SEAT}))["next"].clone();
    let removed = yuna.call(
        "outputs",
        json!({"action": "remove", "seat": SEAT, "output": second}),
    );
    assert_eq!(removed["isError"], json!(false), "{removed}");
    let told = events(
        &mut yuna,
        json!({"seat": SEAT, "after": before_unplug, "kinds": ["output_removed"],
               "wait_ms": 20_000}),
    );
    assert_eq!(told["events"][0]["kind"], json!("output_removed"), "{told}");
    assert_eq!(told["events"][0]["output"], second, "{told}");
    // Its workspace went to the first output with its window, which a workspace the output does
    // not show hides: no output, no rectangle. The agent shows the workspace.
    let hidden = windows_of(&mut yuna)
        .into_iter()
        .find(|candidate| candidate["id"] == json!(window_id))
        .expect("the window is still there");
    assert_eq!(hidden["output"], Value::Null, "{hidden}");
    assert_eq!(hidden["workspace"], json!("away"), "{hidden}");
    let shown = yuna.call(
        "workspaces",
        json!({"action": "focus", "seat": SEAT, "name": "away"}),
    );
    assert_eq!(shown["isError"], json!(false), "{shown}");
    // The unplug told the window hidden, `window_placed` with no output; showing its workspace
    // tells it placed on the first output.
    let placed = wait_for("the window placed on the first output", || {
        let told = events(
            &mut yuna,
            json!({"seat": SEAT, "after": before_unplug, "kinds": ["window_placed"]}),
        );
        told["events"]
            .as_array()?
            .iter()
            .find(|event| event["window"] == window && event["output"] == first["id"])
            .cloned()
    });
    assert!(rect_inside(&placed["place"], &first), "{placed}");
    let on_first = windows_of(&mut yuna)
        .into_iter()
        .find(|candidate| candidate["id"] == json!(window_id))
        .expect("the window is still there");
    assert_eq!(on_first["output"], first["id"], "{on_first}");
    assert!(
        rect_inside(&on_first["rect"], &first),
        "{on_first}\n{first}"
    );
    let captured = yuna.call("capture", json!({"seat": SEAT, "window": window_id}));
    assert_eq!(captured["isError"], json!(false), "{captured}");
    assert!(
        captured["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == json!("image"))),
        "{captured}"
    );

    // The seat's closing ends its programs, and lists what it ended.
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    assert_eq!(closed["isError"], json!(false), "{closed}");
    let ended = closed["json"]["ended"]
        .as_array()
        .unwrap_or_else(|| panic!("{closed}"));
    // A program that ignores its display's end, and the seat's two buses' daemons.
    assert!(ended.contains(&sleeper["pid"]), "{closed}");
    assert!(ended.len() >= 3, "{closed}");
    assert_eq!(closed["json"]["left_running"], json!([]), "{closed}");
    assert_eq!(closed["json"]["closed"], json!(SEAT), "{closed}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A Wayland client written by hand, in Python's standard library alone: a window of 64 × 64
/// pixels, application id `yuna.test.animated`, drawn from two `wl_shm` buffers in turn, each
/// frame committed when the last one's callback comes, for as many seconds as its argument says;
/// then, its last frame called back, it prints `still` and reads until its connection closes,
/// drawing nothing more.
const ANIMATED: &str = r#"
import os, socket, struct, sys, time

def message(target, opcode, payload=b""):
    return struct.pack("=II", target, (8 + len(payload)) << 16 | opcode) + payload

def string(text):
    data = text.encode() + b"\0"
    return struct.pack("=I", len(data)) + data + b"\0" * (-len(data) % 4)

wayland = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
wayland.connect(os.environ["WAYLAND_DISPLAY"])
data = b""

def events():
    """The events that came, each (object, opcode, body); a protocol error ends the client."""
    global data
    chunk = wayland.recv(65536)
    if not chunk:
        sys.exit("the connection closed")
    data += chunk
    found = []
    while len(data) >= 8:
        target, word = struct.unpack("=II", data[:8])
        size = word >> 16
        if len(data) < size:
            break
        found.append((target, word & 0xFFFF, data[8:size]))
        data = data[size:]
    for target, opcode, body in found:
        if target == 1 and opcode == 0:
            sys.exit("a protocol error: %r" % body)
    return found

# wl_display.get_registry, object 2, then wl_display.sync, object 3.
wayland.sendall(message(1, 1, struct.pack("=I", 2)) + message(1, 0, struct.pack("=I", 3)))
names, synced = {}, False
while not synced:
    for target, opcode, body in events():
        if target == 2 and opcode == 0:
            name, length = struct.unpack("=II", body[:8])
            names[body[8:8 + length - 1].decode()] = name
        synced = synced or target == 3

def bind(interface, version, new_id):
    return message(2, 0, struct.pack("=I", names[interface]) + string(interface)
                   + struct.pack("=II", version, new_id))

COMPOSITOR, SHM, WM_BASE, SURFACE, XDG_SURFACE, TOPLEVEL, POOL = 4, 5, 6, 7, 8, 9, 10
BUFFERS = (11, 12)
SIDE = 64
SIZE = SIDE * SIDE * 4
requests = bind("wl_compositor", 4, COMPOSITOR) + bind("wl_shm", 1, SHM)
requests += bind("xdg_wm_base", 1, WM_BASE)
requests += message(COMPOSITOR, 0, struct.pack("=I", SURFACE))
requests += message(WM_BASE, 2, struct.pack("=II", XDG_SURFACE, SURFACE))
requests += message(XDG_SURFACE, 1, struct.pack("=I", TOPLEVEL))
requests += message(TOPLEVEL, 3, string("yuna.test.animated"))
requests += message(SURFACE, 6)
wayland.sendall(requests)
memory = os.memfd_create("buffers")
os.ftruncate(memory, 2 * SIZE)
os.pwrite(memory, b"\x40\x80\xc0\xff" * (SIDE * SIDE) + b"\xc0\x80\x40\xff" * (SIDE * SIDE), 0)
# wl_shm.create_pool's descriptor travels beside its message.
socket.send_fds(wayland, [message(SHM, 0, struct.pack("=Ii", POOL, 2 * SIZE))], [memory])
for index, buffer in enumerate(BUFFERS):
    wayland.sendall(message(POOL, 0, struct.pack("=IiiiiI", buffer, index * SIZE, SIDE, SIDE,
                                                   SIDE * 4, 1)))

def acknowledge(found):
    """Acknowledges each xdg_surface.configure among the events found."""
    configured = False
    for target, opcode, body in found:
        if target == XDG_SURFACE and opcode == 0:
            wayland.sendall(message(XDG_SURFACE, 4, body[:4]))
            configured = True
    return configured

while not acknowledge(events()):
    pass
next_id = 13

def draw(frame):
    """Attaches the frame's buffer, damaged whole, asks its callback, commits; the callback's id."""
    global next_id
    callback, next_id = next_id, next_id + 1
    request = message(SURFACE, 1, struct.pack("=Iii", BUFFERS[frame % 2], 0, 0))
    request += message(SURFACE, 9, struct.pack("=iiii", 0, 0, SIDE, SIDE))
    request += message(SURFACE, 3, struct.pack("=I", callback))
    request += message(SURFACE, 6)
    wayland.sendall(request)
    return callback

until = time.monotonic() + float(sys.argv[1])
waiting, drawn = draw(0), 1
while time.monotonic() < until:
    found = events()
    acknowledge(found)
    if any(target == waiting and opcode == 0 for target, opcode, _ in found):
        waiting, drawn = draw(drawn), drawn + 1
while not any(target == waiting and opcode == 0 for target, opcode, _ in events()):
    pass
print("still", flush=True)
while True:
    acknowledge(events())
"#;

/// The `rest` result of a call with `arguments`.
fn rest(yuna: &mut Yuna, arguments: Value) -> Value {
    let result = yuna.call("rest", arguments);
    assert_eq!(result["isError"], json!(false), "{result}");
    result["json"].clone()
}

/// Runs a call that wakes Yuna until its first frame is drawn, and nothing is armed nor drawn.
fn settle(yuna: &mut Yuna) {
    wait_for("Yuna's rest", || {
        let clock = yuna.call("clock", json!({"action": "now"}));
        let drawn = rest(yuna, json!({}))["frames"].as_u64() >= Some(1);
        let rests =
            clock["json"]["next_deadline_ns"].is_null() && clock["json"]["drawing"].is_null();
        (drawn && rests).then_some(())
    });
}

/// Starts [`ANIMATED`] on [`SEAT`] for `seconds`, and waits for its window.
fn start_animated(yuna: &mut Yuna, seconds: u32) -> Value {
    let script = yuna.folder.join("animated.py");
    fs::write(&script, ANIMATED).expect("the client's script");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "python3", "-I", script, seconds.to_string()
        ]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    let found = yuna.call(
        "windows",
        json!({"seat": SEAT, "app_id": "yuna.test.animated", "wait_ms": 20_000}),
    );
    let log = started["json"]["program"]["log"]
        .as_str()
        .map(|log| fs::read_to_string(log).unwrap_or_default())
        .unwrap_or_default();
    assert_eq!(
        found["json"]["windows"][0]["app_id"],
        json!("yuna.test.animated"),
        "{found}\n{log}\n{}",
        yuna.log()
    );
    started
}

/// The entry of `list` whose `key` is `value`.
fn entry<'a>(list: &'a Value, key: &str, value: &Value) -> Option<&'a Value> {
    list.as_array()?.iter().find(|entry| &entry[key] == value)
}

/// `yuna mcp` at rest, its seat's first frame drawn: a second of `rest` names nothing that woke
/// it and nothing drawn, its seat's or any; its own timer, and the wake that timer caused alone,
/// are left out.
#[test]
fn at_rest_a_second_of_yuna_mcp_names_nothing() {
    let mut yuna = Yuna::start("rest-quiet");
    settle(&mut yuna);
    let nothing = json!({
        "wakes": 0, "sources": [], "clients": [], "unnamed_client_wakes": 0, "x11_clients": [],
        "programs": [],
        "clients_gone": {"clients": 0, "wakes": 0, "commits": 0, "draws": 0},
        "frames": 0, "draw_causes": [],
    });
    for arguments in [
        json!({"seat": SEAT, "wait_ms": 1000}),
        json!({"wait_ms": 1000}),
    ] {
        let mut rested = rest(&mut yuna, arguments.clone());
        for key in ["seat", "since_ns", "now_ns", "wait_ms"] {
            rested.as_object_mut().expect("an object").remove(key);
        }
        assert_eq!(rested, nothing, "{arguments}\n{}", yuna.log());
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// With `--rest-audit` on, a second of `rest` at rest still names nothing: the log's own timer,
/// which the call's request armed, is never counted, in the window nor among Yuna's wakes.
#[test]
fn at_rest_with_the_rest_audit_on_a_second_names_nothing() {
    let mut yuna = Yuna::launch_with_options("rest-quiet-audit", None, &[], &["--rest-audit"]);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT));
    settle(&mut yuna);
    // Past the second the settling calls opened, so that this call's request opens the next.
    std::thread::sleep(Duration::from_millis(1500));
    let mut rested = rest(&mut yuna, json!({"wait_ms": 1500}));
    for key in ["seat", "since_ns", "now_ns", "wait_ms"] {
        rested.as_object_mut().expect("an object").remove(key);
    }
    let nothing = json!({
        "wakes": 0, "sources": [], "clients": [], "unnamed_client_wakes": 0, "x11_clients": [],
        "programs": [],
        "clients_gone": {"clients": 0, "wakes": 0, "commits": 0, "draws": 0},
        "frames": 0, "draw_causes": [],
    });
    assert_eq!(rested, nothing, "{}", yuna.log());
    assert!(
        !rest_audit_lines(&yuna.log()).is_empty(),
        "the requests' seconds were not logged\n{}",
        yuna.log()
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A program whose Wayland client draws as fast as its frames are called back is named by its
/// program, with its commits as the cause of the frames drawn; the clients' source counts its
/// wakes.
#[test]
fn a_program_that_animates_is_named_with_its_commits_as_the_frames_cause() {
    let mut yuna = Yuna::start("rest-animated");
    let started = start_animated(&mut yuna, 600);
    let id = json!(program_id(&started));
    let window = rest(&mut yuna, json!({"seat": SEAT, "wait_ms": 2000}));
    // The program ends before any assertion, which would leave it running.
    yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    let client = entry(&window["clients"], "program", &id)
        .unwrap_or_else(|| panic!("the program is not named: {window}\n{}", yuna.log()))
        .clone();
    eprintln!("in 2 s: {client}");
    assert_eq!(client["seat"], json!(SEAT));
    assert_eq!(client["xwayland"], json!(false));
    assert_eq!(client["pid"], started["json"]["program"]["pid"]);
    let draws = client["draws"].as_u64().expect("draws");
    let commits = client["commits"].as_u64().expect("commits");
    // Its rate follows the machine's load; each commit is a new buffer, drawn once.
    assert!(commits >= 2 && draws >= 1, "{window}");
    assert!(commits <= draws + 1 && draws <= commits + 1, "{window}");
    let commit_frames = entry(&window["draw_causes"], "cause", &json!("commit"))
        .and_then(|cause| cause["frames"].as_u64());
    assert_eq!(commit_frames, Some(draws), "{window}");
    let clients = entry(&window["sources"], "source", &json!("clients"));
    assert_eq!(
        clients.and_then(|source| source["wakes"].as_u64()),
        client["wakes"].as_u64(),
        "{window}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A program that writes to its output is named as such: the programs' output among the
/// sources, and the program by its id, with its output's wakes.
#[test]
fn a_program_writing_to_its_output_is_named() {
    let mut yuna = Yuna::start("rest-output");
    // The seat's first frame drawn first, so that the window draws nothing.
    settle(&mut yuna);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "while :; do echo tick; sleep 0.05; done"
        ]}),
    );
    let id = json!(program_id(&started));
    let window = rest(&mut yuna, json!({"seat": SEAT, "wait_ms": 1000}));
    yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    let output = entry(&window["sources"], "source", &json!("program_output"))
        .and_then(|source| source["wakes"].as_u64())
        .unwrap_or(0);
    assert!(output >= 5, "{window}");
    let program = entry(&window["programs"], "program", &id)
        .unwrap_or_else(|| panic!("the program is not named: {window}"));
    assert_eq!(program["seat"], json!(SEAT));
    assert_eq!(program["output_wakes"].as_u64(), Some(output), "{window}");
    assert_eq!(program["pace_wakes"], json!(0));
    assert_eq!(window["frames"], json!(0), "{window}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A client keeps the program it was resolved to when Yuna accepted it (ADR-0156): the client
/// of a program whose own process has ended is named by that program in `rest` still once the
/// program is forgotten, past the 128 programs remembered.
#[test]
fn a_clients_program_is_named_still_once_the_program_is_forgotten() {
    let mut yuna = Yuna::start("rest-forgotten");
    let script = yuna.folder.join("animated.py");
    fs::write(&script, ANIMATED).expect("the client's script");
    // The shell leaves at once; its client, in its process group, goes on under Yuna.
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "python3 -I \"$0\" 120 &", script
        ]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    let id = json!(program_id(&started));
    let found = yuna.call(
        "windows",
        json!({"seat": SEAT, "app_id": "yuna.test.animated", "wait_ms": 20_000}),
    );
    assert_eq!(
        found["json"]["windows"][0]["app_id"],
        json!("yuna.test.animated"),
        "{found}\n{}",
        yuna.log()
    );
    wait_for("the shell's end", || {
        (program(&mut yuna, 0)["state"] == json!("exited")).then_some(())
    });
    let window = rest(&mut yuna, json!({"seat": SEAT, "wait_ms": 1000}));
    assert!(
        entry(&window["clients"], "program", &id).is_some(),
        "the client is not named by its program: {window}\n{}",
        yuna.log()
    );
    // 128 more that end at once make 129 remembered: the shell, the oldest that ended, goes.
    for _ in 0..128 {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["true"]}),
        );
        assert_eq!(started["isError"], json!(false), "{started}");
        wait_for("a program's end", || {
            let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
            let programs = listed["json"]["programs"].as_array()?.clone();
            let running = programs.iter().filter(|p| p["state"] == json!("running"));
            (running.count() == 0).then_some(())
        });
    }
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    let programs = listed["json"]["programs"].as_array().expect("a list");
    assert_eq!(programs.len(), 128);
    assert!(
        programs.iter().all(|program| program["id"] != id),
        "the shell is still remembered: {listed}"
    );
    let window = rest(&mut yuna, json!({"seat": SEAT, "wait_ms": 1000}));
    let client = entry(&window["clients"], "program", &id).unwrap_or_else(|| {
        panic!(
            "the client lost its program once it was forgotten: {window}\n{}",
            yuna.log()
        )
    });
    assert_eq!(client["seat"], json!(SEAT), "{window}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The lines of the rest audit in Yuna's log.
fn rest_audit_lines(log: &str) -> Vec<String> {
    log.lines()
        .filter(|line| line.contains("rest audit: what woke Yuna in one second"))
        .map(str::to_owned)
        .collect()
}

/// When a rest audit's line was logged, in seconds, from its timestamp,
/// `2026-11-18T04:21:25.983280Z`: within one month, which a test does not cross.
fn logged_at(line: &str) -> f64 {
    let stamp = line.split_whitespace().next().unwrap_or_default();
    let field = |range: std::ops::Range<usize>| -> f64 {
        stamp
            .get(range)
            .and_then(|text| text.parse().ok())
            .unwrap_or_else(|| panic!("no timestamp in {line:?}"))
    };
    let seconds = stamp
        .get(17..)
        .and_then(|text| text.trim_end_matches('Z').parse::<f64>().ok())
        .unwrap_or_else(|| panic!("no timestamp in {line:?}"));
    field(8..10) * 86_400.0 + field(11..13) * 3_600.0 + field(14..16) * 60.0 + seconds
}

/// With `--rest-audit`, Yuna logs one line for each second something woke it, a second apart
/// at least: while a program animates, its seconds name it, by program, with its commits and the
/// frames they caused; its last line names its output, `still` written once its last frame was
/// called back; then nothing, its window still open.
#[test]
fn the_rest_audit_logs_each_second_that_woke_yuna_and_nothing_at_rest() {
    let mut yuna = Yuna::launch_with_options("rest-audit", None, &[], &["--rest-audit"]);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT));
    // 2 s, then still.
    let started = start_animated(&mut yuna, 2);
    let id = program_id(&started);
    // From here no call is made, which would wake Yuna. Its last wake is its output's, `still`;
    // the line of that second comes a second later, later still on a loaded machine.
    let lines = wait_for("the line naming the program's output", || {
        let lines = rest_audit_lines(&yuna.log());
        lines
            .iter()
            .any(|line| line.contains("program_output"))
            .then_some(lines)
    });
    std::thread::sleep(Duration::from_secs(3));
    let later = rest_audit_lines(&yuna.log());
    let named = format!("program {id} seat {SEAT}: ");
    let naming: Vec<&String> = lines.iter().filter(|line| line.contains(&named)).collect();
    yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    eprintln!("{}", lines.join("\n"));
    // One line a second at most: a second begins at a wake after the last one ended, and ends
    // a second after it began.
    for pair in lines.windows(2) {
        let apart = logged_at(&pair[1]) - logged_at(&pair[0]);
        assert!(
            apart >= 0.95,
            "lines {apart:.3} s apart\n{}",
            lines.join("\n")
        );
    }
    assert!(naming.len() >= 2, "{}", lines.join("\n"));
    assert!(
        naming
            .iter()
            .any(|line| line.contains("commit ") && line.contains("clients ")),
        "{}",
        lines.join("\n")
    );
    assert_eq!(later, lines, "Yuna logged at rest\n{}", yuna.log());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A seat's own program, still running, whose environment names a seat that does not exist, is
/// still the seat's: Yuna started it on that seat and has not reaped it, so its pid is its own.
/// Closing the seat ends it, and says so (Stage 1's audit, m1.13-audit-mcp-3). In both
/// containments: the pid the program prints, its namespace's in namespace mode, is the one
/// `spawn` gave as Yuna sees it.
#[test]
fn closing_a_seat_ends_its_own_program_whatever_its_environment_names() {
    for &mode in Mode::ALL {
        closing_a_seat_ends_its_own_program_whatever_its_environment_names_in(mode);
    }
}

fn closing_a_seat_ends_its_own_program_whatever_its_environment_names_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("close-named", mode);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "echo shell=$$; export YUNA_SEAT=99; exec sleep 600"
        ]}),
    );
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let program = &started["json"]["program"];
    let pid = program["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    let root = seat_root(yuna.child.id() as i32, pid);
    assert_eq!(as_yuna_sees(root, printed(&log, "shell")), pid);
    wait_for("the exec of sleep, its environment naming seat 99", || {
        let environ = fs::read(format!("/proc/{pid}/environ")).ok()?;
        environ
            .split(|&byte| byte == 0)
            .any(|entry| entry == b"YUNA_SEAT=99")
            .then_some(())
    });
    let listed = yuna.call("spawn", json!({"action": "list", "seat": SEAT}));
    assert_eq!(
        listed["json"]["programs"][0]["state"],
        json!("running"),
        "{listed}"
    );
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    // `close` answers once the processes it found are gone. What happened is read before the
    // process is ended by hand, so that a failure leaves nothing running.
    let outlived = alive(pid);
    let _ = kill_process(Pid::from_raw(pid).expect("a pid"), Signal::KILL);
    eprintln!("seat close answered: {closed}");
    assert!(
        !outlived,
        "seat {SEAT}'s own running program, pid {pid}, outlived its seat's closing: {closed}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A process left in the group of a seat's program that ended, adopted by the program's
/// guardian, whose environment names a seat that never existed, is still the seat's: its seat's
/// init says so, whatever its environment names, so closing the seat ends it. In both
/// containments: the pid the program prints reads as Yuna sees it.
#[test]
fn closing_a_seat_ends_an_orphan_whose_environment_names_a_seat_that_never_was() {
    for &mode in Mode::ALL {
        closing_a_seat_ends_an_orphan_whose_environment_names_a_seat_that_never_was_in(mode);
    }
}

fn closing_a_seat_ends_an_orphan_whose_environment_names_a_seat_that_never_was_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("close-never", mode);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "(export YUNA_SEAT=99; exec sleep 600) & echo orphan=$!"
        ]}),
    );
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let log = PathBuf::from(
        started["json"]["program"]["log"]
            .as_str()
            .unwrap_or_else(|| panic!("{started}")),
    );
    let printed_orphan = printed(&log, "orphan");
    let yuna_pid = yuna.child.id() as i32;
    // The shell has left at once, maybe before its pid could be read: the seat's init is
    // Yuna's one, the seat its one program's.
    let roots = seat_inits(yuna_pid);
    assert_eq!(roots.len(), 1, "one seat's init: {roots:?}");
    let root = roots[0];
    let orphan = as_yuna_sees(root, printed_orphan);
    wait_for(
        "the orphan's adoption by the program's guardian, its environment naming seat 99",
        || {
            let environ = fs::read(format!("/proc/{orphan}/environ")).ok()?;
            let named = environ
                .split(|&byte| byte == 0)
                .any(|entry| entry == b"YUNA_SEAT=99");
            // The program's guardian: the one guardian of the seat, whose tree still runs.
            let guardians = guardians_under(root);
            (named && guardians.len() == 1 && parent_of(orphan) == Some(guardians[0])).then_some(())
        },
    );
    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    let outlived = alive(orphan);
    let _ = kill_process(Pid::from_raw(orphan).expect("a pid"), Signal::KILL);
    assert!(
        !outlived,
        "the orphan outlived its seat's closing: {closed}"
    );
    assert!(
        closed["json"]["ended"]
            .as_array()
            .is_some_and(|ended| ended.contains(&json!(orphan))),
        "{closed}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Whether process `pid`'s environment names seat `seat` in `YUNA_SEAT`.
fn names_seat(pid: i32, seat: u64) -> bool {
    let wanted = format!("YUNA_SEAT={seat}");
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| {
        environ
            .split(|&byte| byte == 0)
            .any(|entry| entry == wanted.as_bytes())
    })
}

/// A seat's own program, still running, and a child of it, whose environments name another seat
/// that exists, are still the seat's: the seat's init decides, whatever the environment says,
/// so that a program of seat 2 that sets `YUNA_SEAT=3` while seat 3 exists cannot outlive seat
/// 2's closing. Seat 3's own program runs on. In both containments: the pid the program prints
/// reads as Yuna sees it.
#[test]
fn closing_a_seat_ends_its_program_and_its_child_whose_environments_name_another_seat() {
    for &mode in Mode::ALL {
        closing_a_seat_ends_its_program_and_its_child_naming_another_seat_in(mode);
    }
}

fn closing_a_seat_ends_its_program_and_its_child_naming_another_seat_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("close-other", mode);
    let other = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(other["json"]["seat"], json!(3), "{other}");
    let neighbour = yuna.start_program(3, &["sleep", "600"], &BTreeMap::new(), false);
    let neighbour = neighbour["pid"].as_i64().expect("a pid") as i32;
    let program = yuna.start_program(
        SEAT,
        &[
            "sh",
            "-c",
            "(export YUNA_SEAT=3; exec sleep 600) & echo child=$!; \
             export YUNA_SEAT=3; exec sleep 600",
        ],
        &BTreeMap::new(),
        false,
    );
    if !contained_as(&program, mode, &yuna.log()) {
        return;
    }
    let pid = program["pid"].as_i64().expect("a pid") as i32;
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    let root = seat_root(yuna.child.id() as i32, pid);
    let child = as_yuna_sees(root, printed(&log, "child"));
    wait_for(
        "the program's and its child's exec of sleep, their environments naming seat 3",
        || (names_seat(pid, 3) && names_seat(child, 3)).then_some(()),
    );
    assert_eq!(parent_of(child), Some(pid));

    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    // What happened is read before the processes are ended by hand, so that a failure leaves
    // nothing running.
    let outlived: Vec<i32> = [pid, child].into_iter().filter(|&p| alive(p)).collect();
    for process in [pid, child] {
        let _ = kill_process(Pid::from_raw(process).expect("a pid"), Signal::KILL);
    }
    assert!(
        outlived.is_empty(),
        "seat {SEAT}'s program {pid} and its child {child}: {outlived:?} outlived the seat's \
         closing: {closed}"
    );
    let ended = &closed["json"]["ended"];
    assert!(
        ended
            .as_array()
            .is_some_and(|ended| ended.contains(&json!(pid)) && ended.contains(&json!(child))),
        "{closed}"
    );
    assert!(alive(neighbour), "seat 3's program ended with seat {SEAT}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// How long a test waits, at most, for the processes of a Yuna that was killed to end: generous,
/// for a machine under load. None is a timed measurement.
const GONE_BOUND: Duration = Duration::from_secs(20);

/// How a test asks Yuna to contain its seats' programs
/// ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// In namespaces, as Yuna asks by default.
    Namespace,
    /// As a tree, as a kernel that refuses the namespaces leaves it: a debug build's switch.
    #[cfg(debug_assertions)]
    Tree,
}

impl Mode {
    /// Every mode a test of this build can ask for.
    const ALL: &[Mode] = &[
        Mode::Namespace,
        #[cfg(debug_assertions)]
        Mode::Tree,
    ];

    /// Its name, as `spawn` gives a program's `containment`.
    fn name(self) -> &'static str {
        match self {
            Mode::Namespace => "namespace",
            #[cfg(debug_assertions)]
            Mode::Tree => "tree",
        }
    }

    /// The variables that ask Yuna for it.
    fn variables(self) -> Vec<(&'static str, &'static str)> {
        match self {
            Mode::Namespace => Vec::new(),
            #[cfg(debug_assertions)]
            Mode::Tree => vec![(yuna::mcp::SEATS_IN_TREE_MODE, "1")],
        }
    }
}

/// Whether `program`, as `spawn` gives it, runs contained as `mode` asked. A kernel that refuses
/// the namespaces gives tree mode where namespace mode was asked: the test skips it then, with
/// why, and fails instead where [`REQUIRE_NAMESPACES`] is `1`.
fn contained_as(program: &Value, mode: Mode, log: &str) -> bool {
    let containment = &program["containment"];
    if containment == &json!(mode.name()) {
        return true;
    }
    assert_eq!(mode, Mode::Namespace, "{program}");
    assert!(
        std::env::var_os(REQUIRE_NAMESPACES).is_none_or(|value| value != "1"),
        "{REQUIRE_NAMESPACES}=1, but the seat runs in {containment}\n{log}"
    );
    eprintln!("namespace mode skipped: the seat runs in {containment}");
    false
}

/// The program process `pid` runs, as its first argument names it, its folder left out: what a
/// process run by its full path is known by. A kernel may give it as its name only the first 15
/// bytes of that path.
fn runs(pid: i32) -> String {
    let command = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = command.split(|&byte| byte == 0).next().unwrap_or_default();
    let first = String::from_utf8_lossy(first);
    first.rsplit('/').next().unwrap_or_default().to_owned()
}

/// Each process `/proc` shows now: its parent, its session, its state and its name.
fn every_process() -> Vec<(i32, i32, i32, char, String)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            let name = stat[stat.find('(')? + 1..stat.rfind(')')?].to_owned();
            let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
            let state = fields.first()?.chars().next()?;
            let parent = fields.get(1)?.parse().ok()?;
            let session = fields.get(3)?.parse().ok()?;
            Some((pid, parent, session, state, name))
        })
        .collect()
}

/// The living processes under `roots`, `roots` included, by pid with their names: those whose
/// exit is done left out.
fn trees_of(roots: &[i32]) -> Vec<(i32, String)> {
    let processes = every_process();
    let mut found = Vec::new();
    let mut to_visit: Vec<i32> = roots.to_vec();
    while let Some(pid) = to_visit.pop() {
        if let Some((_, _, _, state, name)) = processes.iter().find(|process| process.0 == pid)
            && !matches!(state, 'Z' | 'X')
        {
            found.push((pid, name.clone()));
        }
        to_visit.extend(
            processes
                .iter()
                .filter(|process| process.1 == pid)
                .map(|process| process.0),
        );
    }
    found
}

/// The name process `pid` gives itself, its `comm`: `yuna-init` for a seat's init and its
/// guardians, which name themselves so.
fn name_of(pid: i32) -> Option<String> {
    let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned())
}

/// The pid process `pid` has in its own PID namespace: the last of its `NSpid:` line, the pid a
/// program prints of itself. Yuna's own where the process is in Yuna's namespace.
fn own_pid(pid: i32) -> Option<i32> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))?;
    line.split_whitespace().last()?.parse().ok()
}

/// The first process of each seat's init of Yuna `yuna`: Yuna's children named `yuna-init`.
fn seat_inits(yuna: i32) -> Vec<i32> {
    every_process()
        .into_iter()
        .filter(|(_, parent, _, _, name)| *parent == yuna && name == "yuna-init")
        .map(|(pid, ..)| pid)
        .collect()
}

/// The first process of the seat's init that process `pid`, as Yuna sees it, is under: the
/// process above it that is Yuna's child, a `yuna-init`.
fn seat_root(yuna: i32, pid: i32) -> i32 {
    let mut current = pid;
    for _ in 0..64 {
        let parent = parent_of(current).unwrap_or_else(|| panic!("process {current} has ended"));
        if parent == yuna {
            assert_eq!(
                name_of(current).as_deref(),
                Some("yuna-init"),
                "process {pid} is under Yuna's child {current}, not a seat's init"
            );
            return current;
        }
        current = parent;
    }
    panic!("process {pid} is not under Yuna {yuna}");
}

/// The guardians of the seat whose init's first process is `root`: the `yuna-init` children of
/// the seat's init, the namespace's pid 1 in namespace mode, `root` itself in tree mode.
fn guardians_under(root: i32) -> Vec<i32> {
    let processes = every_process();
    let inits_children = |parent: i32| {
        processes
            .iter()
            .filter(move |process| process.1 == parent && process.4 == "yuna-init")
            .map(|process| process.0)
    };
    let init = inits_children(root)
        .find(|&child| own_pid(child) == Some(1))
        .unwrap_or(root);
    inits_children(init).collect()
}

/// The guardian of the program whose own process, as Yuna sees it, is `program`, in the seat
/// whose init's first process is `root`: its parent, one of the seat's guardians.
fn guardian_of(root: i32, program: i32) -> i32 {
    let guardian = parent_of(program).unwrap_or_else(|| panic!("program {program} has ended"));
    let guardians = guardians_under(root);
    assert!(
        guardians.contains(&guardian),
        "program {program}'s parent {guardian} is not among its seat's guardians {guardians:?}"
    );
    guardian
}

/// The pid, as Yuna sees it, of the process of the seat whose init's first process is `root`
/// that prints `printed` as its own pid: the same in tree mode, its namespace's in namespace
/// mode. Waits for it, at most [`PATIENCE`].
fn as_yuna_sees(root: i32, printed: i32) -> i32 {
    wait_for(
        &format!("the process that prints itself as {printed}"),
        || {
            trees_of(&[root])
                .into_iter()
                .map(|(pid, _)| pid)
                .find(|&pid| pid != root && own_pid(pid) == Some(printed))
        },
    )
}

/// A pidfd of process `pid`, which names it and no later process; none once it is gone.
fn pidfd_of(pid: i32) -> Option<OwnedFd> {
    rustix::process::pidfd_open(Pid::from_raw(pid)?, rustix::process::PidfdFlags::empty()).ok()
}

/// Whether the process of `pidfd` has exited, read without waiting.
fn has_exited(pidfd: &OwnedFd) -> bool {
    let mut fds = [rustix::event::PollFd::new(
        pidfd,
        rustix::event::PollFlags::IN,
    )];
    let now = rustix::event::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    rustix::event::poll(&mut fds, Some(&now)).is_ok_and(|ready| ready > 0)
}

/// Processes SIGKILLed through their pidfds when dropped: those a failed test must not leave.
struct KillOnDrop(Vec<(i32, OwnedFd)>);

impl KillOnDrop {
    /// The pids of those that still run once `bound` has passed, or none sooner.
    fn still_running_after(&self, bound: Duration) -> Vec<i32> {
        let until = Instant::now() + bound;
        loop {
            let running: Vec<i32> = self
                .0
                .iter()
                .filter(|(_, pidfd)| !has_exited(pidfd))
                .map(|(pid, _)| *pid)
                .collect();
            if running.is_empty() || Instant::now() >= until {
                return running;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        for (_, pidfd) in &self.0 {
            let _ = rustix::process::pidfd_send_signal(pidfd.as_fd(), Signal::KILL);
        }
    }
}

/// How a test ends its Yuna.
#[derive(Debug, Clone, Copy)]
enum Killing {
    /// SIGKILL to Yuna alone, as Claude Code ends an MCP server it waited 500 ms for.
    Process,
    /// SIGTERM to its process group, then SIGKILL 2 s later, as Codex ends an MCP server.
    Group,
}

/// A `yuna mcp` that contains its seats as `mode` says runs a program whose tree ignores
/// SIGTERM, with a child, and a double fork with `setsid` and `env -i` that leaves a sleeper
/// behind; then it is killed as `killing` says. Every process under it, the seat's init and
/// guardians included, taken by pidfd before, is gone within [`GONE_BOUND`]: the init dies with
/// Yuna, and its tree with it. No X11 program runs: no Xwayland is among them.
fn a_killed_yuna_leaves_nothing_of_its_seats(mode: Mode, killing: Killing) {
    let mut yuna = Yuna::launch(
        &format!("killed-{}-{killing:?}", mode.name()),
        None,
        &mode.variables(),
    );
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let (sh, setsid, sleep) = (in_path("sh"), in_path("setsid"), in_path("sleep"));
    let script = format!(
        "trap '' TERM; {sleep} 600 & (env -i {setsid} {sh} -c 'exec {sleep} 600' &); \
         exec {sleep} 600",
        sh = sh.display(),
        setsid = setsid.display(),
        sleep = sleep.display(),
    );
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", script]}),
    );
    assert_eq!(
        started["isError"],
        json!(false),
        "{started}\n{}",
        yuna.log()
    );
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let yuna_pid = yuna.child.id() as i32;
    let members = wait_for("the escaped sleeper, under Yuna", || {
        let mut members = trees_of(&[yuna_pid]);
        members.retain(|&(pid, _)| pid != yuna_pid);
        let sleepers = members.iter().filter(|&&(pid, _)| runs(pid) == "sleep");
        (sleepers.count() == 3).then_some(members)
    });
    // Taken while Yuna lives, so that each names its process and no later one.
    let seat = KillOnDrop(
        members
            .iter()
            .filter_map(|&(pid, _)| pidfd_of(pid).map(|pidfd| (pid, pidfd)))
            .collect(),
    );
    let group = Pid::from_raw(yuna_pid).expect("its pid");
    match killing {
        Killing::Process => kill_process(group, Signal::KILL).expect("SIGKILL is sent"),
        Killing::Group => {
            rustix::process::kill_process_group(group, Signal::TERM).expect("SIGTERM is sent");
            std::thread::sleep(Duration::from_secs(2));
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
    let left = seat.still_running_after(GONE_BOUND);
    let left: Vec<&(i32, String)> = members
        .iter()
        .filter(|(pid, _)| left.contains(pid))
        .collect();
    assert!(
        left.is_empty(),
        "{mode:?}, {killing:?}: still running after {GONE_BOUND:?}: {left:?}\n{}",
        yuna.log()
    );
}

#[test]
fn a_yuna_killed_by_sigkill_leaves_nothing_of_its_seats() {
    for &mode in Mode::ALL {
        a_killed_yuna_leaves_nothing_of_its_seats(mode, Killing::Process);
    }
}

#[test]
fn a_yuna_whose_group_is_killed_as_codex_does_leaves_nothing_of_its_seats() {
    for &mode in Mode::ALL {
        a_killed_yuna_leaves_nothing_of_its_seats(mode, Killing::Group);
    }
}

/// A program that exits leaving a child keeps its place among the 64 that run at once until the
/// child ends: its tree, not its first process, is counted. Stopped, its tree ends, and its
/// place is free again. In both containments.
#[test]
fn a_program_that_exits_leaving_a_child_keeps_its_place_among_the_64() {
    for &mode in Mode::ALL {
        a_program_that_exits_leaving_a_child_keeps_its_place_among_the_64_in(mode);
    }
}

fn a_program_that_exits_leaving_a_child_keeps_its_place_among_the_64_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("places", mode);
    let wrapper = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", "sleep 600 & exit 0"]}),
    );
    if !contained_as(&wrapper["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let wrapper = program_id(&wrapper);
    let left = wait_for("the wrapper's end", || {
        let left = program(&mut yuna, 0);
        (left["state"] == json!("exited")).then_some(left)
    });
    assert_eq!(left["group_running"], json!(true), "{left}");
    for _ in 1..yuna::mcp::MAX_RUNNING {
        let started = yuna.call(
            "spawn",
            json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
        );
        assert_eq!(started["isError"], json!(false), "{started}");
    }
    let refused = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(
        refused.to_string().contains("programs run already"),
        "refused for the 64 programs: {refused}"
    );
    let stopped = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": wrapper}),
    );
    assert_eq!(stopped["isError"], json!(false), "{stopped}");
    wait_for("the wrapper's tree's end", || {
        (program(&mut yuna, 0)["group_running"] == json!(false)).then_some(())
    });
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// Freezing a program stops its whole tree, a child that left its process group and its session
/// included, and thawing continues it. In both containments.
#[test]
fn freezing_a_program_stops_a_child_that_left_its_process_group() {
    for &mode in Mode::ALL {
        freezing_a_program_stops_a_child_that_left_its_process_group_in(mode);
    }
}

fn freezing_a_program_stops_a_child_that_left_its_process_group_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("freeze-tree", mode);
    let script = format!(
        "{} {} 600 & exec sleep 600",
        in_path("setsid").display(),
        in_path("sleep").display()
    );
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", script]}),
    );
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let id = program_id(&started);
    let pid = started["json"]["program"]["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    let session = |pid: i32| {
        every_process()
            .into_iter()
            .find(|process| process.0 == pid)
            .map(|process| process.2)
    };
    let child = wait_for("the child in a session of its own", || {
        trees_of(&[pid])
            .into_iter()
            .map(|(child, _)| child)
            .find(|&child| child != pid && runs(child) == "sleep" && session(child) != session(pid))
    });
    let frozen = yuna.call(
        "spawn",
        json!({"action": "freeze", "seat": SEAT, "program": id}),
    );
    assert_eq!(frozen["isError"], json!(false), "{frozen}");
    // Answered once every process of the tree is stopped.
    let states = (state_of(pid), state_of(child));
    let thawed = yuna.call(
        "spawn",
        json!({"action": "thaw", "seat": SEAT, "program": id}),
    );
    assert_eq!(thawed["isError"], json!(false), "{thawed}");
    wait_for("the child's continue", || {
        (state_of(child) != Some('T')).then_some(())
    });
    let stopped = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    assert_eq!(stopped["isError"], json!(false), "{stopped}");
    assert_eq!(states, (Some('T'), Some('T')), "the program and its child");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A client is named by the program whose tree its process is in, as the seat's init tells: one
/// a program started, and one a program's double fork with `setsid` left behind, which neither
/// its parents nor its group tie to the program any more. In both containments.
#[test]
fn a_client_is_named_by_the_program_whose_tree_it_is_in_a_setsid_double_fork_too() {
    for &mode in Mode::ALL {
        a_client_is_named_by_the_program_whose_tree_it_is_in_a_setsid_double_fork_too_in(mode);
    }
}

fn a_client_is_named_by_the_program_whose_tree_it_is_in_a_setsid_double_fork_too_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("client-tree", mode);
    let script = yuna.folder.join("animated.py");
    fs::write(&script, ANIMATED).expect("the client's script");
    let child = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "python3 -I \"$0\" 120 & wait", script
        ]}),
    );
    if !contained_as(&child["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let child = json!(program_id(&child));
    let escaped = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", "(setsid python3 -I \"$0\" 120 &); exit 0", script
        ]}),
    );
    let escaped = json!(program_id(&escaped));
    wait_for("both clients' windows", || {
        let found = yuna.call(
            "windows",
            json!({"seat": SEAT, "app_id": "yuna.test.animated"}),
        );
        let windows = found["json"]["windows"].as_array()?.len();
        (windows == 2).then_some(())
    });
    let window = rest(&mut yuna, json!({"seat": SEAT, "wait_ms": 1000}));
    for id in [&child, &escaped] {
        assert!(
            entry(&window["clients"], "program", id).is_some(),
            "no client named by program {id}: {window}\n{}",
            yuna.log()
        );
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A seat's init killed under Yuna ends the seat's programs: they are told ended, `killed` with
/// their end unknown, their trees ended, and the seat's next program starts another init. In
/// both containments.
#[test]
fn a_seat_whose_init_was_killed_tells_its_programs_ended_and_starts_another() {
    for &mode in Mode::ALL {
        a_seat_whose_init_was_killed_tells_its_programs_ended_and_starts_another_in(mode);
    }
}

fn a_seat_whose_init_was_killed_tells_its_programs_ended_and_starts_another_in(mode: Mode) {
    let mut yuna = Yuna::start_contained("init-killed", mode);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(started["isError"], json!(false), "{started}");
    if !contained_as(&started["json"]["program"], mode, &yuna.log()) {
        return;
    }
    let inits = seat_inits(yuna.child.id() as i32);
    assert_eq!(inits.len(), 1, "one seat's init: {inits:?}");
    let first = KillOnDrop(
        trees_of(&inits)
            .iter()
            .filter_map(|&(pid, _)| pidfd_of(pid).map(|pidfd| (pid, pidfd)))
            .collect(),
    );
    kill_process(Pid::from_raw(inits[0]).expect("a pid"), Signal::KILL).expect("SIGKILL");
    let ended = wait_for("the program told ended", || {
        let ended = program(&mut yuna, 0);
        (ended["group_running"] == json!(false)).then_some(ended)
    });
    assert_eq!(ended["state"], json!("killed"), "{ended}");
    let left = first.still_running_after(GONE_BOUND);
    assert!(left.is_empty(), "the seat outlived its init: {left:?}");
    let again = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(again["isError"], json!(false), "{again}\n{}", yuna.log());
    assert_eq!(
        program(&mut yuna, 1)["state"],
        json!("running"),
        "{}",
        yuna.log()
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A `yuna` whose `yuna-init` is not beside it, a binary copied alone, starts no program: `spawn
/// start` fails with the path it looked at and how to build it, and Yuna runs on.
#[test]
fn a_missing_yuna_init_fails_a_start_with_its_path_and_yuna_runs_on() {
    let alone = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("yuna-without-init-{}", std::process::id()));
    let _ = fs::remove_dir_all(&alone);
    fs::create_dir_all(&alone).expect("its folder");
    let binary = alone.join("yuna");
    // A link of the same file: `/proc/self/exe` names the path it was run by.
    fs::hard_link(env!("CARGO_BIN_EXE_yuna"), &binary)
        .or_else(|_| fs::copy(env!("CARGO_BIN_EXE_yuna"), &binary).map(|_| ()))
        .expect("yuna alone");
    let mut yuna = Yuna::launch_binary(&binary, test_folder("no-init"), None, &[], &[]);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let refused = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    let text = refused["content"][0]["text"].as_str().unwrap_or_default();
    let missing = alone.join("yuna-init");
    let listed = yuna.call("seat", json!({"action": "list"}));
    let status = yuna.close_and_wait();
    let _ = fs::remove_dir_all(&alone);
    assert_eq!(refused["isError"], json!(true), "{refused}");
    assert!(
        text.contains(&*missing.to_string_lossy()) && text.contains("cargo build -p yuna-process"),
        "{text}"
    );
    assert_eq!(listed["json"]["seats"][0]["seat"], json!(SEAT), "{listed}");
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A field of `/proc/<pid>/status`, such as `CapAmb`; none once it is gone.
fn status_field(pid: i32, field: &str) -> Option<String> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix(field)
            .and_then(|rest| rest.strip_prefix(':'))
            .map(|value| value.trim().to_owned())
    })
}

/// The children of `yuna` whose name is `name`.
fn children_named(yuna: i32, name: &str) -> Vec<i32> {
    every_process()
        .into_iter()
        .filter(|(_, parent, _, _, named)| *parent == yuna && named == name)
        .map(|(pid, ..)| pid)
        .collect()
}

/// A connection to X display `display`, `:<n>`, through its abstract socket, which libxcb tries
/// first: a connection waiting there starts its seat's Xwayland.
fn connect_x11(display: &str) -> std::os::unix::net::UnixStream {
    use std::os::linux::net::SocketAddrExt;
    let number = display
        .strip_prefix(':')
        .and_then(|rest| rest.split('.').next())
        .unwrap_or_else(|| panic!("{display} is no local display"));
    let address =
        std::os::unix::net::SocketAddr::from_abstract_name(format!("/tmp/.X11-unix/X{number}"))
            .expect("the display's address");
    std::os::unix::net::UnixStream::connect_addr(&address).expect("the display's socket")
}

/// Starts, on [`SEAT`], a program with accessibility that prints its environment, and connects to
/// its seat's X display: the seat's two dbus-daemons and its Xwayland, Yuna's own processes
/// outside the seat's init, start. Gives their pids, Xwayland's then the buses', and the
/// connection, which keeps Xwayland from ending idle.
fn start_xwayland_and_buses(yuna: &mut Yuna) -> (i32, [i32; 2], std::os::unix::net::UnixStream) {
    let yuna_pid = yuna.child.id() as i32;
    let program = yuna.start_program(
        SEAT,
        &["sh", "-c", "env; sleep 600"],
        &BTreeMap::new(),
        true,
    );
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    let display = printed_variable(&log, "DISPLAY").expect("its seat's X display");
    let connection = connect_x11(&display);
    let xwayland = wait_for("Xwayland", || {
        children_named(yuna_pid, "Xwayland").first().copied()
    });
    let buses = wait_for("the buses' daemons", || {
        Some([
            bus_daemon(yuna_pid, SEAT, "a11y")?,
            bus_daemon(yuna_pid, SEAT, "session")?,
        ])
    });
    (xwayland, buses, connection)
}

/// A `yuna mcp` killed by SIGKILL leaves no Xwayland and no seat's dbus-daemon, neither its
/// accessibility bus's nor its session bus's: started outside the seats' inits, each has SIGKILL
/// as its parent-death signal
/// ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)).
/// Their pidfds are taken while Yuna lives, so that each names its process and no later one.
#[test]
fn a_yuna_killed_by_sigkill_leaves_no_xwayland_and_no_bus() {
    let mut yuna = Yuna::start("killed-own");
    let (xwayland, buses, _connection) = start_xwayland_and_buses(&mut yuna);
    let own = KillOnDrop(
        [xwayland, buses[0], buses[1]]
            .into_iter()
            .filter_map(|pid| pidfd_of(pid).map(|pidfd| (pid, pidfd)))
            .collect(),
    );
    assert_eq!(
        own.0.len(),
        3,
        "Xwayland {xwayland} and the buses {buses:?} live"
    );
    let yuna_pid = Pid::from_raw(yuna.child.id() as i32).expect("its pid");
    kill_process(yuna_pid, Signal::KILL).expect("SIGKILL is sent");
    let left = own.still_running_after(GONE_BOUND);
    assert!(
        left.is_empty(),
        "Xwayland {xwayland} and the buses {buses:?}: still running after {GONE_BOUND:?}: \
         {left:?}\n{}",
        yuna.log()
    );
}

/// Xwayland and a seat's dbus-daemons keep none of Yuna's ambient capabilities (ADR-0174): a Yuna
/// run with every capability of its user namespace in its ambient set, as `unshare --keep-caps`
/// gives them, passes none on. Skipped, with why, where no user namespace can be made; a failure
/// there where namespaces are required.
#[test]
fn xwayland_and_a_seats_bus_keep_none_of_yunas_ambient_capabilities() {
    let unshare =
        std::env::var_os("YUNA_UNSHARE").map_or_else(|| in_path("unshare"), PathBuf::from);
    let wrapper: Vec<std::ffi::OsString> = vec![
        unshare.into_os_string(),
        "--user".into(),
        "--map-current-user".into(),
        "--keep-caps".into(),
    ];
    if !unshare_works(&wrapper) {
        return;
    }
    let mut yuna = Yuna::launch_wrapped("capamb", &wrapper);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(
        created["json"]["seat"],
        json!(SEAT),
        "{created}\n{}",
        yuna.log()
    );
    let own = status_field(yuna.child.id() as i32, "CapAmb").expect("Yuna's own");
    assert_ne!(own, "0000000000000000", "Yuna holds no ambient capability");
    let (xwayland, buses, _connection) = start_xwayland_and_buses(&mut yuna);
    // Ended here should the test fail, whatever Yuna's end does to them.
    let _own = KillOnDrop(
        [xwayland, buses[0], buses[1]]
            .into_iter()
            .filter_map(|pid| pidfd_of(pid).map(|pidfd| (pid, pidfd)))
            .collect(),
    );
    for (name, pid) in [
        ("Xwayland", xwayland),
        ("the accessibility bus's daemon", buses[0]),
        ("the session bus's daemon", buses[1]),
    ] {
        assert_eq!(
            status_field(pid, "CapAmb").as_deref(),
            Some("0000000000000000"),
            "{name}, pid {pid}, keeps Yuna's {own}"
        );
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A process left under no program, its guardian killed directly, gets its seat's grace as a
/// program's processes do
/// ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)):
/// SIGTERM and SIGCONT, then SIGKILL 2 s later. One that ends half a second after SIGTERM has the
/// time to, when its seat closes and when Yuna stops, in both containments.
#[test]
fn a_process_under_no_program_gets_its_seats_grace() {
    for &mode in Mode::ALL {
        for by_closing in [true, false] {
            a_process_under_no_program_gets_its_seats_grace_in(mode, by_closing);
        }
    }
}

fn a_process_under_no_program_gets_its_seats_grace_in(mode: Mode, by_closing: bool) {
    let ending = if by_closing { "close" } else { "stop" };
    let mut yuna = Yuna::start_contained(&format!("no-program-{ending}"), mode);
    let ended = yuna.folder.join("ended");
    // A shell that answers SIGTERM half a second later, by a file, under the program.
    let script = r#"sh -c 'trap "sleep 0.5; echo ended > \"\$0\"; exit 0" TERM; echo left=$$; while :; do sleep 0.1; done' "$1" & exec sleep 600"#;
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": [
            "sh", "-c", script, "sh", ended
        ]}),
    );
    let spawned = &started["json"]["program"];
    if !contained_as(spawned, mode, &yuna.log()) {
        return;
    }
    let pid = spawned["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    let log = PathBuf::from(spawned["log"].as_str().expect("a log"));
    let root = seat_root(yuna.child.id() as i32, pid);
    let left = as_yuna_sees(root, printed(&log, "left"));
    let guardian = guardian_of(root, pid);
    kill_process(Pid::from_raw(guardian).expect("a pid"), Signal::KILL).expect("SIGKILL");
    wait_for("the program's tree told ended", || {
        (program(&mut yuna, 0)["group_running"] == json!(false)).then_some(())
    });
    assert!(
        alive(left),
        "{mode:?}: the process left under no program has ended"
    );
    if by_closing {
        let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
        assert_eq!(closed["isError"], json!(false), "{closed}");
    } else {
        let status = yuna.close_and_wait();
        assert!(status.success(), "{status}\n{}", yuna.log());
    }
    let outlived = alive(left);
    let _ = kill_process(Pid::from_raw(left).expect("a pid"), Signal::KILL);
    assert!(
        fs::read_to_string(&ended).is_ok_and(|text| text == "ended\n"),
        "{mode:?}, {ending}: the process under no program had no grace\n{}",
        yuna.log()
    );
    assert!(!outlived, "{mode:?}, {ending}: it outlived its seat");
    if by_closing {
        let status = yuna.close_and_wait();
        assert!(status.success(), "{status}\n{}", yuna.log());
    }
}

/// A seat's init whose namespace's pid 1 was killed while its first process, stopped, cannot end
/// yet: the end of file of its socket wakes Yuna once, not at each round, so that `rest` names no
/// wake of it for a second; its program is told ended, and once its first process ends, the
/// seat's next program starts another init. Namespace mode alone: in tree mode the first process
/// is the init, whose socket closes as it ends.
#[test]
fn an_init_whose_pid_one_ended_first_does_not_wake_yuna_at_each_round() {
    let mut yuna = Yuna::start_contained("init-eof", Mode::Namespace);
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    if !contained_as(&started["json"]["program"], Mode::Namespace, &yuna.log()) {
        return;
    }
    let inits = seat_inits(yuna.child.id() as i32);
    assert_eq!(inits.len(), 1, "one seat's init: {inits:?}");
    let first = inits[0];
    let pid_one = every_process()
        .into_iter()
        .find(|process| process.1 == first && process.4 == "yuna-init")
        .map(|process| process.0)
        .expect("the namespace's pid 1");
    // Ended by SIGKILL, stopped or not, should the test fail.
    let _first = KillOnDrop(vec![(first, pidfd_of(first).expect("its pidfd"))]);
    let first_pid = Pid::from_raw(first).expect("a pid");
    kill_process(first_pid, Signal::STOP).expect("SIGSTOP");
    wait_for("the first process stopped", || {
        (state_of(first) == Some('T')).then_some(())
    });
    kill_process(Pid::from_raw(pid_one).expect("a pid"), Signal::KILL).expect("SIGKILL");
    wait_for("the program told ended", || {
        (program(&mut yuna, 0)["group_running"] == json!(false)).then_some(())
    });
    let rested = rest(&mut yuna, json!({"wait_ms": 1000}));
    // `rest` lists only the sources that woke Yuna in its window: none listed is none counted.
    let wakes = entry(&rested["sources"], "source", &json!("seat_init"))
        .and_then(|source| source["wakes"].as_u64())
        .unwrap_or(0);
    kill_process(first_pid, Signal::CONT).expect("SIGCONT");
    assert!(
        wakes <= 1,
        "the init's socket woke Yuna {wakes} times: {rested}"
    );
    wait_for("the first process's end", || (!alive(first)).then_some(()));
    let again = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    assert_eq!(again["isError"], json!(false), "{again}\n{}", yuna.log());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A seat names how its programs are contained from its first program on, as `spawn`'s programs
/// do ([ADR-0174](../../../docs/adr/0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)):
/// null when it is created, its program's containment once one started, in both containments.
#[test]
fn a_seat_names_its_containment_from_its_first_program_on() {
    for &mode in Mode::ALL {
        a_seat_names_its_containment_from_its_first_program_on_in(mode);
    }
}

fn a_seat_names_its_containment_from_its_first_program_on_in(mode: Mode) {
    let folder = test_folder(&format!("seat-containment-{}", mode.name()));
    let mut yuna = Yuna::launch_in(folder, None, &mode.variables(), &[]);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(
        created["json"].get("containment"),
        Some(&json!(null)),
        "{created}"
    );
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sleep", "600"]}),
    );
    let spawned = &started["json"]["program"];
    if !contained_as(spawned, mode, &yuna.log()) {
        return;
    }
    let listed = yuna.call("seat", json!({"action": "list"}));
    assert_eq!(
        listed["json"]["seats"][0]["containment"], spawned["containment"],
        "{listed}"
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A program that `freeze` cannot stop whole is refused with what was missed; the rest of its
/// tree stays stopped, so `run_percent` says it is frozen. The process that cannot stop waits in
/// the kernel for a `vfork` whose child stopped itself before its exec, a wait SIGSTOP does not
/// end; Python's `ctypes` calls the C library's `vfork`. The program is then killed, never
/// continued: its child ran Python on its parent's memory, which the parent would run on.
#[test]
fn a_freeze_that_misses_a_process_leaves_the_program_frozen() {
    let mut yuna = Yuna::start("freeze-missed");
    let script = "import ctypes, os, signal, time\n\
                  libc = ctypes.CDLL(None)\n\
                  print('parent=%d' % os.getpid(), flush=True)\n\
                  if libc.vfork() == 0:\n    os.kill(os.getpid(), signal.SIGSTOP)\n    os._exit(0)\n\
                  time.sleep(600)\n";
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["python3", "-I", "-c", script]}),
    );
    let id = program_id(&started);
    let pid = started["json"]["program"]["pid"]
        .as_i64()
        .unwrap_or_else(|| panic!("{started}")) as i32;
    // Held in vfork: its child has stopped itself, and it waits for that child in the kernel. A
    // `D` alone is not enough: Python's start, reading its files on a loaded machine, shows it.
    wait_for("the program held in vfork", || {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
        let child: i32 = children.split_whitespace().next()?.parse().ok()?;
        (state_of(child) == Some('T') && state_of(pid) == Some('D')).then_some(())
    });
    let frozen = yuna.call(
        "spawn",
        json!({"action": "freeze", "seat": SEAT, "program": id}),
    );
    let listed = program(&mut yuna, 0);
    let stopped = yuna.call(
        "spawn",
        json!({"action": "stop", "seat": SEAT, "program": id, "force": true}),
    );
    assert_eq!(frozen["isError"], json!(true), "{frozen}");
    assert!(frozen.to_string().contains("missed"), "{frozen}");
    assert_eq!(listed["run_percent"], json!(0), "{listed}");
    assert_eq!(stopped["isError"], json!(false), "{stopped}");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// The variables of the user's home and folders that a test gives Yuna, which its programs must
/// not see (ADR-0105), and the system's folders, which they keep.
const USERS_FOLDERS: &[(&str, &str)] = &[
    ("HOME", "/nonexistent/user"),
    ("XDG_CONFIG_HOME", "/nonexistent/user/config"),
    ("XDG_DATA_HOME", "/nonexistent/user/data"),
    ("XDG_CACHE_HOME", "/nonexistent/user/cache"),
    ("XDG_STATE_HOME", "/nonexistent/user/state"),
    ("XDG_CONFIG_DIRS", "/nonexistent/etc/xdg"),
    ("XDG_DATA_DIRS", "/nonexistent/share"),
];

/// The four XDG base folders a seat's home holds.
const XDG_HOMES: [&str; 4] = [
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
];

/// A folder's permissions, its type left out.
fn mode_of(folder: &std::path::Path) -> u32 {
    fs::metadata(folder)
        .unwrap_or_else(|error| panic!("{}: {error}", folder.display()))
        .permissions()
        .mode()
        & 0o777
}

/// A seat's programs share a throwaway home
/// ([ADR-0105](../../../docs/adr/0105-an-agents-programs-on-a-throwaway-home.md)): made in
/// Yuna's `TMPDIR` at the seat's first program, readable by the user alone, with `HOME` and the
/// four XDG base folders inside it, never the user's, which Yuna was given; a file one program
/// writes there another finds; `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` stay Yuna's; a variable the
/// agent names in `env` wins, the others staying in the home; each seat has its own. The seat's
/// home goes with its closing, and the folder of homes with Yuna.
#[test]
fn a_seats_programs_share_a_throwaway_home_that_goes_with_the_seat() {
    let mut yuna = Yuna::launch("home", None, USERS_FOLDERS);
    for seat in [SEAT, 3] {
        let created = yuna.call("seat", json!({"action": "create"}));
        assert_eq!(created["json"]["seat"], json!(seat), "{created}");
    }
    assert!(
        !yuna.homes_folder().exists(),
        "the homes are made before any program"
    );
    let env = BTreeMap::new();
    let writer = yuna.start_program(
        SEAT,
        &[
            "sh",
            "-c",
            "mkdir -p \"$XDG_CONFIG_HOME/app\"; echo kept > \"$XDG_CONFIG_HOME/app/settings\"; \
             env; sleep 600",
        ],
        &env,
        false,
    );
    let writer_log = PathBuf::from(writer["log"].as_str().expect("a log"));
    let home = PathBuf::from(printed_variable(&writer_log, "HOME").expect("HOME"));
    assert!(
        home.starts_with(yuna.homes_folder()),
        "{} is not in the seat's throwaway home",
        home.display()
    );
    let mut inside = Vec::new();
    for name in XDG_HOMES {
        let folder = PathBuf::from(
            printed_variable(&writer_log, name).unwrap_or_else(|| panic!("no {name}")),
        );
        assert!(
            folder.starts_with(&home) && folder != home,
            "{name}={}",
            folder.display()
        );
        inside.push(folder);
    }
    inside.sort();
    inside.dedup();
    assert_eq!(inside.len(), XDG_HOMES.len(), "{inside:?}");
    assert_eq!(
        printed_variable(&writer_log, "XDG_CONFIG_DIRS").as_deref(),
        Some("/nonexistent/etc/xdg")
    );
    assert_eq!(
        printed_variable(&writer_log, "XDG_DATA_DIRS").as_deref(),
        Some("/nonexistent/share")
    );
    assert!(home.is_dir(), "{}", home.display());
    for folder in [yuna.homes_folder(), home.clone()] {
        assert_eq!(mode_of(&folder), 0o700, "{}", folder.display());
    }
    let config = PathBuf::from(printed_variable(&writer_log, "XDG_CONFIG_HOME").expect("set"));
    assert_eq!(
        fs::read_to_string(config.join("app/settings")).expect("the file the program wrote"),
        "kept\n"
    );

    // Another program of the seat finds it.
    let reader = yuna.start_program(
        SEAT,
        &[
            "sh",
            "-c",
            "echo found=$(cat \"$XDG_CONFIG_HOME/app/settings\"); env; sleep 600",
        ],
        &env,
        false,
    );
    let reader_log = PathBuf::from(reader["log"].as_str().expect("a log"));
    assert_eq!(
        printed_variable(&reader_log, "found").as_deref(),
        Some("kept")
    );
    assert_eq!(
        printed_variable(&reader_log, "HOME").as_deref(),
        home.to_str()
    );
    // One that names HOME gets its own, and the XDG folders still in the seat's home.
    let own = BTreeMap::from([("HOME".to_owned(), "/nonexistent/own".to_owned())]);
    let named = yuna.start_program(SEAT, &["sh", "-c", "env; sleep 600"], &own, false);
    let named_log = PathBuf::from(named["log"].as_str().expect("a log"));
    assert_eq!(
        printed_variable(&named_log, "HOME").as_deref(),
        Some("/nonexistent/own")
    );
    assert_eq!(
        printed_variable(&named_log, "XDG_CONFIG_HOME").as_deref(),
        config.to_str()
    );
    // Another seat's programs have another home.
    let neighbour = yuna.start_program(3, &["sh", "-c", "env; sleep 600"], &env, false);
    let neighbour_log = PathBuf::from(neighbour["log"].as_str().expect("a log"));
    let neighbour_home = PathBuf::from(printed_variable(&neighbour_log, "HOME").expect("HOME"));
    assert!(
        neighbour_home.starts_with(yuna.homes_folder()) && neighbour_home != home,
        "{}",
        neighbour_home.display()
    );

    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    assert_eq!(closed["isError"], json!(false), "{closed}");
    assert!(!home.exists(), "{} outlived its seat", home.display());
    assert!(neighbour_home.is_dir(), "{}", neighbour_home.display());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    assert!(
        !yuna.homes_folder().exists(),
        "{} outlived Yuna",
        yuna.homes_folder().display()
    );
}

/// A `yuna mcp` killed by SIGKILL leaves its seats' homes in `TMPDIR`: the next one removes
/// their folder when it starts, under its runtime folder's rule (ADR-0105): when its lock file's
/// lock is free, whatever pid its name holds, a retry's `yuna-mcp-homes-<pid>-<n>` too, and one
/// with no lock file. It keeps a folder whose lock is held; a link, which it does not follow;
/// and any other name, a runtime folder's among them. A live Yuna holds its own homes' lock.
#[test]
fn an_old_yunas_homes_are_removed_at_start_and_a_living_ones_kept() {
    use yuna::mcp::LOCK_FILE;
    let top = test_folder("homes-stale");
    let temp = top.join("tmp");
    let gone = temp.join("yuna-mcp-homes-999999999");
    let gone_retry = temp.join("yuna-mcp-homes-999999998-1");
    let locked = temp.join("yuna-mcp-homes-999999997");
    let no_lock = temp.join("yuna-mcp-homes-999999996");
    let link = temp.join("yuna-mcp-homes-999999995");
    let runtime_folder = temp.join("yuna-mcp-999999994");
    let unrelated = temp.join("yuna-mcp-homes-notes");
    let elsewhere = top.join("elsewhere");
    for folder in [
        &gone,
        &gone_retry,
        &locked,
        &no_lock,
        &runtime_folder,
        &unrelated,
        &elsewhere,
    ] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder.join("seat-2/.config"))
            .expect("a folder");
        fs::write(folder.join("seat-2/.config/settings"), "kept\n").expect("a file");
        if folder != &no_lock {
            fs::write(folder.join(LOCK_FILE), "").expect("a lock file");
        }
    }
    std::os::unix::fs::symlink(&elsewhere, &link).expect("a link");
    let held = fs::File::open(locked.join(LOCK_FILE)).expect("the lock file");
    held.try_lock().expect("the lock, as a live Yuna holds it");

    let mut yuna = Yuna::start_in(top);
    assert_eq!(yuna.temp_dir(), temp);
    for removed in [&gone, &gone_retry, &no_lock] {
        assert!(
            !removed.exists(),
            "{} is left\n{}",
            removed.display(),
            yuna.log()
        );
    }
    for kept in [&locked, &runtime_folder, &unrelated, &elsewhere] {
        assert!(
            kept.join("seat-2/.config/settings").exists(),
            "{} is gone",
            kept.display()
        );
    }
    assert!(fs::symlink_metadata(&link).is_ok_and(|link| link.file_type().is_symlink()));
    yuna.start_program(SEAT, &["sleep", "600"], &BTreeMap::new(), false);
    let own_lock = fs::File::open(yuna.homes_folder().join(LOCK_FILE)).expect("its lock file");
    assert!(
        matches!(own_lock.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "a live Yuna's lock is free"
    );
    assert_eq!(
        staging_folders(&temp, "yuna-mcp-homes-"),
        Vec::<String>::new()
    );
    drop(held);
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A panic of Yuna's state removes its seats' homes as it removes its folder
/// ([ADR-0105](../../../docs/adr/0105-an-agents-programs-on-a-throwaway-home.md),
/// [ADR-0080](../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)).
#[cfg(debug_assertions)]
#[test]
fn a_panic_of_the_state_removes_the_seats_homes() {
    let mut yuna = Yuna::launch("panic-home", None, PANIC_ON_CLOCK);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let program = yuna.start_program(
        SEAT,
        &["sh", "-c", "env; sleep 600"],
        &BTreeMap::new(),
        false,
    );
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    let home = PathBuf::from(printed_variable(&log, "HOME").expect("HOME"));
    assert!(
        home.is_dir() && home.starts_with(yuna.homes_folder()),
        "{}",
        home.display()
    );
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    assert!(
        !yuna.homes_folder().exists(),
        "{} outlived the panic",
        yuna.homes_folder().display()
    );
}

/// A panic follows the link to the seats' homes only into the temporary folder Yuna chose. A
/// seat's program can reach that link, in the programs' folder, which holds its runtime folder:
/// one points it at a folder of the user's elsewhere that bears the homes' folder's own name,
/// and the panic keeps that folder.
#[cfg(debug_assertions)]
#[test]
fn a_panic_never_follows_the_homes_link_out_of_yunas_temporary_folder() {
    use yuna::mcp::HOMES_LINK;
    let mut yuna = Yuna::launch("panic-link", None, PANIC_ON_CLOCK);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let elsewhere = yuna
        .folder
        .join("elsewhere")
        .join(format!("yuna-mcp-homes-{}", yuna.child.id()));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&elsewhere)
        .expect("a folder of the user's");
    fs::write(elsewhere.join("kept"), "the user's\n").expect("a file of the user's");
    let env = BTreeMap::from([
        ("ELSEWHERE".to_owned(), elsewhere.display().to_string()),
        ("LINK".to_owned(), HOMES_LINK.to_owned()),
    ]);
    let program = yuna.start_program(
        SEAT,
        &[
            "sh",
            "-c",
            "ln -sfn \"$ELSEWHERE\" \"$XDG_RUNTIME_DIR/../../$LINK\" && echo linked=$$; \
             exec sleep 600",
        ],
        &env,
        false,
    );
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    printed(&log, "linked");
    assert_eq!(
        fs::read_link(yuna.programs_folder().join(HOMES_LINK)).expect("the link"),
        elsewhere
    );
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    assert!(
        elsewhere.join("kept").exists(),
        "{} was removed through the link",
        elsewhere.display()
    );
}

/// Nor does a panic follow a link put at the homes' folder's own name: a seat's program may
/// remove the folder, put there a link to a folder of the user's, and point the programs'
/// folder's link at it with a final slash, which makes the system follow a link; the panic keeps
/// the user's folder.
#[cfg(debug_assertions)]
#[test]
fn a_panic_never_follows_a_link_put_at_the_homes_folders_name() {
    use yuna::mcp::HOMES_LINK;
    let mut yuna = Yuna::launch("panic-slash", None, PANIC_ON_CLOCK);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let elsewhere = yuna.folder.join("elsewhere");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&elsewhere)
        .expect("a folder of the user's");
    fs::write(elsewhere.join("kept"), "the user's\n").expect("a file of the user's");
    let homes = yuna.homes_folder();
    let env = BTreeMap::from([
        ("ELSEWHERE".to_owned(), elsewhere.display().to_string()),
        ("HOMES".to_owned(), homes.display().to_string()),
        ("LINK".to_owned(), HOMES_LINK.to_owned()),
    ]);
    let program = yuna.start_program(
        SEAT,
        &[
            "sh",
            "-c",
            "rm -r \"$HOMES\" && ln -s \"$ELSEWHERE\" \"$HOMES\" && \
             ln -sfn \"$HOMES/\" \"$XDG_RUNTIME_DIR/../../$LINK\" && echo linked=$$; \
             exec sleep 600",
        ],
        &env,
        false,
    );
    let log = PathBuf::from(program["log"].as_str().expect("a log"));
    printed(&log, "linked");
    assert_eq!(
        fs::read_link(yuna.programs_folder().join(HOMES_LINK))
            .expect("the link")
            .into_os_string(),
        format!("{}/", homes.display()).as_str()
    );
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    assert!(
        elsewhere.join("kept").exists(),
        "{} was emptied through the link",
        elsewhere.display()
    );
}

/// The home program `log` printed, with `env`.
fn printed_home(log: &std::path::Path) -> PathBuf {
    PathBuf::from(printed_variable(log, "HOME").expect("HOME"))
}

/// Starts a program on [`SEAT`] that prints its environment; gives its home.
fn start_in_home(yuna: &mut Yuna) -> PathBuf {
    let program = yuna.start_program(
        SEAT,
        &["sh", "-c", "env; sleep 600"],
        &BTreeMap::new(),
        false,
    );
    printed_home(&PathBuf::from(program["log"].as_str().expect("a log")))
}

/// The folder of the seats' homes, removed while Yuna runs, as a cleaner of the temporary folder
/// such as systemd-tmpfiles' age rule may, is made again at the next program, under the same
/// rules: readable by the user alone, locked, and named by the programs' folder's link. A folder
/// another process put at its name is not Yuna's: the new one takes another name, no home is
/// made in the other, and Yuna removes its own alone.
#[test]
fn a_homes_folder_removed_while_yuna_runs_is_made_again() {
    use yuna::mcp::{HOMES_LINK, LOCK_FILE};
    let mut yuna = Yuna::start("homes-again");
    let first = start_in_home(&mut yuna);
    assert!(
        first.starts_with(yuna.homes_folder()),
        "{}",
        first.display()
    );
    fs::remove_dir_all(yuna.homes_folder()).expect("the homes' folder removed, as a cleaner does");

    let again = start_in_home(&mut yuna);
    assert_eq!(
        again, first,
        "the folder takes its name again, which is free"
    );
    for folder in [yuna.homes_folder(), again.clone()] {
        assert_eq!(mode_of(&folder), 0o700, "{}", folder.display());
    }
    let lock = fs::File::open(yuna.homes_folder().join(LOCK_FILE)).expect("its lock file");
    assert!(
        matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)),
        "the folder made again is not locked"
    );
    let link = yuna.programs_folder().join(HOMES_LINK);
    assert_eq!(fs::read_link(&link).expect("the link"), yuna.homes_folder());

    // Removed again, and another's folder put at its name.
    fs::remove_dir_all(yuna.homes_folder()).expect("the homes' folder removed");
    let theirs = yuna.homes_folder();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&theirs)
        .expect("another's folder");
    fs::write(theirs.join("theirs"), "").expect("another's file");
    let moved = start_in_home(&mut yuna);
    let folder = moved.parent().expect("the homes' folder").to_owned();
    let own_name = format!("yuna-mcp-homes-{}-", yuna.child.id());
    assert!(
        folder.parent() == Some(yuna.temp_dir().as_path())
            && folder
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&own_name)),
        "{}",
        moved.display()
    );
    assert!(
        !theirs.join(format!("seat-{SEAT}")).exists(),
        "a home was made in another's folder"
    );
    assert_eq!(fs::read_link(&link).expect("the link"), folder);

    let closed = yuna.call("seat", json!({"action": "close", "seat": SEAT}));
    assert_eq!(closed["isError"], json!(false), "{closed}");
    assert!(!moved.exists(), "{} outlived its seat", moved.display());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    assert!(!folder.exists(), "{} outlived Yuna", folder.display());
    assert!(
        theirs.join("theirs").exists(),
        "another's folder was removed"
    );
}

/// A homes' folder that a program made again at its name, its `mkdir -p "$HOME/.cache"` after a
/// cleaner of the temporary folder removed Yuna's, holds no lock: Yuna's stop leaves it, not
/// being the folder Yuna made, and the next `yuna mcp` that starts with the same temporary folder
/// sweeps it.
#[test]
fn a_homes_folder_a_program_made_again_is_swept_at_the_next_start() {
    let folder = test_folder("homes-remade");
    let mut first = Yuna::start_in(folder.clone());
    let home = start_in_home(&mut first);
    let homes = first.homes_folder();
    fs::remove_dir_all(&homes).expect("the homes' folder removed, as a cleaner does");
    fs::DirBuilder::new()
        .recursive(true)
        .create(home.join(".cache"))
        .expect("made again, as a program's mkdir -p does");
    let status = first.close_and_wait();
    assert!(status.success(), "{status}\n{}", first.log());
    assert!(
        homes.join("seat-2/.cache").exists(),
        "Yuna removed a folder it did not make"
    );

    let mut second = Yuna::start_in(folder);
    assert!(
        !homes.exists(),
        "{} is left\n{}",
        homes.display(),
        second.log()
    );
    let status = second.close_and_wait();
    assert!(status.success(), "{status}\n{}", second.log());
}

/// In a temporary folder every user shares, another user may take, before Yuna's first program,
/// each name its homes' folder would have taken in turn: `yuna-mcp-homes-<pid>`, which holds
/// Yuna's pid, and the numbered ones after it. The folder then takes a name no one could
/// foresee, and the others are left as they were.
#[test]
fn a_homes_folder_whose_names_are_taken_takes_another() {
    let mut yuna = Yuna::start("homes-taken");
    let temp = yuna.temp_dir();
    let pid = yuna.child.id();
    let taken: Vec<PathBuf> = std::iter::once(format!("yuna-mcp-homes-{pid}"))
        .chain((1..100).map(|n| format!("yuna-mcp-homes-{pid}-{n}")))
        .map(|name| temp.join(name))
        .collect();
    for folder in &taken {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(folder)
            .expect("a name taken");
    }
    let home = start_in_home(&mut yuna);
    let folder = home.parent().expect("the homes' folder").to_owned();
    assert!(
        folder.parent() == Some(temp.as_path()) && !taken.contains(&folder),
        "{}",
        home.display()
    );
    for other in &taken {
        assert!(
            fs::read_dir(other).is_ok_and(|mut entries| entries.next().is_none()),
            "{} was changed",
            other.display()
        );
    }
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    assert!(!folder.exists(), "{} outlived Yuna", folder.display());
    assert!(taken.iter().all(|other| other.is_dir()));
}

/// In a temporary folder every user shares, another user may take the name under which a Yuna's
/// homes' folder was made before it got its own, which held Yuna's pid: a folder Yuna cannot
/// remove. The homes' folder is still made, and the other left as it was.
#[test]
fn a_homes_folder_is_made_whatever_folder_another_user_put_in_its_way() {
    let mut yuna = Yuna::start("homes-staging");
    let taken = yuna
        .temp_dir()
        .join(format!(".yuna-mcp-homes-{}-starting", yuna.child.id()));
    // Another user's folder in a sticky `/tmp` cannot be removed: here, its file is in a folder
    // the test may not write.
    let shut = taken.join("theirs");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&shut)
        .expect("another's folder");
    fs::write(shut.join("file"), "").expect("another's file");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o500)).expect("shut");
    let started = yuna.call(
        "spawn",
        json!({"action": "start", "seat": SEAT, "command": ["sh", "-c", "env; sleep 600"]}),
    );
    // Opened again before anything is asserted, so that the test's folder can be removed.
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).expect("opened");
    assert_eq!(
        started["isError"],
        json!(false),
        "{started}\n{}",
        yuna.log()
    );
    let home = printed_home(&PathBuf::from(
        started["json"]["program"]["log"].as_str().expect("a log"),
    ));
    assert!(home.starts_with(yuna.homes_folder()), "{}", home.display());
    assert!(shut.join("file").exists(), "another's folder was changed");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A capture's encoder that panics fails its capture alone
/// ([ADR-0080](../../../docs/adr/0080-what-survives-a-failure-and-yunas-own-panics.md)): the
/// call is answered with `isError`, the encoder is no longer counted, and Yuna goes on. The
/// panics are asked through `YUNA_PANIC_IN_ENCODERS`, which a debug build alone has: the first
/// `MAX_ENCODERS` + 1 encoders panic, more than a count that kept them would let start, the
/// machine's limit being four at most, so that each of those captures fails as its encoder's,
/// none refused for encoders running; the next is encoded.
#[cfg(debug_assertions)]
#[test]
fn an_encoders_panic_fails_its_capture_alone() {
    use yuna::mcp::{MAX_ENCODERS, PANIC_IN_ENCODERS};
    let panics = (MAX_ENCODERS + 1).to_string();
    let mut yuna = Yuna::launch(
        "encoder-panic",
        None,
        &[
            (PANIC_IN_ENCODERS, panics.as_str()),
            ("RUST_BACKTRACE", "0"),
        ],
    );
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    for _ in 0..=MAX_ENCODERS {
        let failed = yuna.call("capture", json!({"seat": SEAT}));
        assert_eq!(failed["isError"], json!(true), "{failed}");
        assert_eq!(
            failed["content"][0]["text"],
            json!("the capture's encoder failed"),
            "{failed}"
        );
    }
    let captured = yuna.call("capture", json!({"seat": SEAT}));
    assert_eq!(captured["isError"], json!(false), "{captured}");
    assert!(
        captured["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part["type"] == json!("image"))),
        "{captured}"
    );
    assert!(
        yuna.log().contains("panicked at"),
        "no encoder panicked\n{}",
        yuna.log()
    );
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A capture whose encoder panicked gives back the 5 MB it reserved for its answer (ADR-0179):
/// once it has failed, the 31 `rest` waits of 1 MiB that fill the 32 MiB Yuna may hold for its
/// client all wait, where its reservation kept would leave room for 27, and a 32nd is refused,
/// counting the 31 waits alone.
#[cfg(debug_assertions)]
#[test]
fn an_encoders_panic_gives_its_captures_reservation_back() {
    use yuna::mcp::PANIC_IN_ENCODERS;
    let mut yuna = Yuna::launch(
        "encoder-panic-reserved",
        None,
        &[(PANIC_IN_ENCODERS, "1"), ("RUST_BACKTRACE", "0")],
    );
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let failed = yuna.call("capture", json!({"seat": SEAT}));
    assert_eq!(
        failed["content"][0]["text"],
        json!("the capture's encoder failed"),
        "{failed}"
    );
    for _ in 0..31 {
        yuna.send("rest", json!({"wait_ms": 40_000}));
    }
    let (_, calls) = taken(&yuna.call("rest", json!({"wait_ms": 40_000})));
    assert_eq!(calls, 31, "{}", yuna.log());
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
}

/// A folder another put at the homes' folder's name, once Yuna's was removed, is not Yuna's: a
/// panic of Yuna's state leaves it, as a stop does.
#[cfg(debug_assertions)]
#[test]
fn a_panic_leaves_a_folder_put_at_the_homes_folders_name() {
    let mut yuna = Yuna::launch("panic-replaced", None, PANIC_ON_CLOCK);
    let created = yuna.call("seat", json!({"action": "create"}));
    assert_eq!(created["json"]["seat"], json!(SEAT), "{created}");
    let home = start_in_home(&mut yuna);
    assert!(home.starts_with(yuna.homes_folder()));
    fs::remove_dir_all(yuna.homes_folder()).expect("removed, as a cleaner does");
    let theirs = yuna.homes_folder();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&theirs)
        .expect("another's folder");
    fs::write(theirs.join("theirs"), "").expect("another's file");
    yuna.send("clock", json!({}));
    let status = yuna.wait_for_exit();
    assert_eq!(status.code(), Some(101), "{status}\n{}", yuna.log());
    assert!(
        theirs.join("theirs").exists(),
        "the panic removed another's folder at the homes' name"
    );
}

/// The same, stopped on purpose.
#[test]
fn a_stop_leaves_a_folder_put_at_the_homes_folders_name() {
    let mut yuna = Yuna::start("stop-replaced");
    let home = start_in_home(&mut yuna);
    assert!(home.starts_with(yuna.homes_folder()));
    fs::remove_dir_all(yuna.homes_folder()).expect("removed, as a cleaner does");
    let theirs = yuna.homes_folder();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&theirs)
        .expect("another's folder");
    fs::write(theirs.join("theirs"), "").expect("another's file");
    let status = yuna.close_and_wait();
    assert!(status.success(), "{status}\n{}", yuna.log());
    assert!(
        theirs.join("theirs").exists(),
        "the stop removed another's folder"
    );
}
