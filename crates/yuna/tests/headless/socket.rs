//! The IPC socket and `yuna msg`, against `yuna --headless --agent-seat` run as a process, as the
//! owner's other projects run it
//! ([ADR-0180](../../../../docs/adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)
//! to [ADR-0184](../../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)):
//! SlimeEngine's `resized` through `yuna msg`, uwui's and Pluto's queries, the output commands'
//! answers, what a broken or hostile client meets, a Yuna older than its `yuna msg`, a Yuna in a
//! PID namespace of its own, the socket's file, and `yuna msg` without a socket to ask or before a
//! reply it cannot read; and, in the story's own process, a connection that leaves Yuna at rest.
//! Every reply a story reads from Yuna is checked against the contract file's shapes
//! (`socket_contract.rs`). The subscriptions' stories are in `socket/subscription.rs`.
//!
//! Each story's Yuna runs in a folder of its own, its runtime folder and its log there, kept
//! when the story fails. The window is a client of the story's own process
//! (`Client::connect_to_process`): its windows' pid is the story's.

#[path = "../common/folders.rs"]
mod folders;
#[path = "../common/namespaces.rs"]
mod namespaces;
#[path = "../common/socket_contract.rs"]
mod socket_contract;
mod subscription;

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use namespaces::unshare_works;

use rustix::process::Pid;
use serde_json::{Value, json};
use yuna::ipc::{MAX_CONNECTIONS, MAX_LINE, PROTOCOL};
use yuna::rest::Source;

use crate::client::Client;
use crate::traces::dies_with_test::dies_with_test;
use crate::traces::yuna_run;
use crate::{RED, manual_compositor};
use folders::fresh_folder;
use socket_contract::assert_reply_held;

/// The longest a step may take: a debug build of Yuna starts llvmpipe, and CI's runners are slow.
const PATIENCE: Duration = Duration::from_secs(60);

/// How often a story asks again for what it waits for.
const POLL: Duration = Duration::from_millis(50);

/// A `yuna --headless --agent-seat` of a story's own.
struct Yuna {
    /// The process started: Yuna, or the wrapper it runs under.
    child: Child,
    /// Yuna's own process, which SIGTERM stops: `child`, or the wrapper's child.
    pid: Pid,
    folder: PathBuf,
    log: PathBuf,
    /// Its Wayland socket.
    wayland: PathBuf,
    /// Its IPC socket, as it printed it.
    socket: PathBuf,
    /// Whether it failed to stop well: its folder is then kept, for its log.
    failed: bool,
}

/// Starts `yuna --headless --agent-seat` with `arguments` and `variables` in `folder`, whose
/// `runtime` folder is its `XDG_RUNTIME_DIR`, under `wrapper`, a program and its options, when
/// one is given: the process, and the lines it prints up to its `YUNA_SOCKET`, or all of them if
/// it prints none.
fn spawn(
    folder: &Path,
    wrapper: &[OsString],
    arguments: &[&str],
    variables: &[(&str, &str)],
) -> (Child, mpsc::Receiver<Vec<String>>) {
    let runtime = folder.join("runtime");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&runtime)
        .expect("a runtime folder");
    let yuna = OsStr::new(env!("CARGO_BIN_EXE_yuna"));
    let mut command = match wrapper.split_first() {
        Some((program, options)) => {
            let mut command = Command::new(program);
            command.args(options).arg(yuna);
            command
        }
        None => Command::new(yuna),
    };
    command
        .args(["--headless", "--agent-seat"])
        .args(arguments)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("YUNA_LOG", "info")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("YUNA_SOCKET")
        .envs(variables.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(File::create(folder.join("yuna.log")).expect("Yuna's log"));
    crate::renderer::draw_with_test_renderer(&mut command);
    dies_with_test(&mut command);
    let mut child = command.spawn().expect("the yuna binary runs");
    // Read on a thread of its own, so that a Yuna that never prints fails the story in time.
    let stdout = child.stdout.take().expect("its standard output");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = Vec::new();
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let last = line.starts_with("YUNA_SOCKET=");
            lines.push(line);
            if last {
                break;
            }
        }
        let _ = sender.send(lines);
    });
    (child, receiver)
}

impl Yuna {
    /// Starts it in a fresh folder named after `name`.
    fn start(name: &str, arguments: &[&str], variables: &[(&str, &str)]) -> Yuna {
        Yuna::start_in(
            fresh_folder(&format!("socket-{name}")),
            &[],
            arguments,
            variables,
        )
    }

    /// Starts it in `folder`, under `wrapper` when one is given, and checks what it printed:
    /// `WAYLAND_DISPLAY=wayland-N` first, `YUNA_SOCKET=` last, `yuna-N` beside it, a socket the
    /// user's alone.
    fn start_in(
        folder: PathBuf,
        wrapper: &[OsString],
        arguments: &[&str],
        variables: &[(&str, &str)],
    ) -> Yuna {
        let (child, printed) = spawn(&folder, wrapper, arguments, variables);
        let log = folder.join("yuna.log");
        let pid = Pid::from_child(&child);
        let mut yuna = Yuna {
            child,
            pid,
            folder,
            log,
            wayland: PathBuf::new(),
            socket: PathBuf::new(),
            failed: false,
        };
        let lines = printed.recv_timeout(PATIENCE).unwrap_or_default();
        let wayland = lines
            .first()
            .and_then(|line| line.strip_prefix("WAYLAND_DISPLAY="))
            .map(str::to_owned);
        let socket = lines
            .last()
            .and_then(|line| line.strip_prefix("YUNA_SOCKET="))
            .map(PathBuf::from);
        let (Some(wayland), Some(socket)) = (wayland, socket) else {
            yuna.failed = true;
            panic!(
                "yuna printed no sockets: {lines:?}\n{}",
                yuna_run::log_tail(&yuna.log)
            );
        };
        let runtime = yuna.folder.join("runtime");
        let number = wayland.strip_prefix("wayland-").expect("wayland-N");
        assert_eq!(socket, runtime.join(format!("yuna-{number}")), "{lines:?}");
        let metadata = fs::metadata(&socket).expect("the IPC socket's file");
        assert!(metadata.file_type().is_socket());
        assert_eq!(
            metadata.permissions().mode() & 0o777,
            0o600,
            "the socket is the user's alone"
        );
        yuna.wayland = runtime.join(wayland);
        yuna.socket = socket;
        if !wrapper.is_empty() {
            // Yuna printed its sockets: the wrapper has started it, its one child.
            let wrapper = yuna.pid.as_raw_nonzero().get();
            let started = yuna_process::living_under(wrapper, &[])
                .into_iter()
                .find(|process| process.parent == wrapper)
                .and_then(|process| Pid::from_raw(process.pid));
            yuna.pid = started.expect("Yuna under its wrapper");
        }
        yuna
    }

    /// Runs `yuna msg` with `arguments`, its socket named by `YUNA_SOCKET`.
    fn msg(&self, arguments: &[&str]) -> Output {
        msg_command(arguments)
            .env("YUNA_SOCKET", &self.socket)
            .output()
            .expect("yuna msg runs")
    }

    /// `yuna msg --json` with `arguments`, which must answer: what it printed, as JSON.
    fn msg_json(&self, arguments: &[&str]) -> Value {
        let output = self.msg(&[&["--json"][..], arguments].concat());
        assert!(
            output.status.success(),
            "yuna msg --json {arguments:?}: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("yuna msg --json prints JSON")
    }

    /// Every window, as `yuna msg --json windows` gives them.
    fn windows(&self) -> Vec<Value> {
        match self.msg_json(&["windows"]) {
            Value::Array(windows) => windows,
            other => panic!("yuna msg --json windows printed {other}, not an array"),
        }
    }

    /// Waits until `found` gives something, or fails with `what` and Yuna's log.
    fn wait_for<T>(&self, what: &str, mut found: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = found() {
                return found;
            }
            assert!(
                Instant::now() < until,
                "{what} did not come\n{}",
                yuna_run::log_tail(&self.log)
            );
            std::thread::sleep(POLL);
        }
    }

    /// Stops Yuna with SIGTERM, as an agent does: it ends well, its IPC socket removed. Its log
    /// holds no warning of the event loop's: each source of the socket was in the loop while
    /// needed alone, and taken out once.
    fn stop(mut self) {
        if let Err(why) = yuna_run::stop_on_sigterm_of(self.pid, &mut self.child, &self.log) {
            self.failed = true;
            panic!("{why}");
        }
        assert!(!self.socket.exists(), "the IPC socket was left behind");
        let log = fs::read_to_string(&self.log).unwrap_or_default();
        if let Some(warning) = log.lines().find(|line| line.contains("calloop")) {
            self.failed = true;
            panic!("the event loop warned: {warning}");
        }
    }
}

impl Drop for Yuna {
    /// Ends Yuna if it still runs; its folder goes, unless it failed or the story panics.
    fn drop(&mut self) {
        yuna_run::end_run(&mut self.child, &self.folder, self.failed);
    }
}

/// `yuna msg` with `arguments`, without any socket variable of the story's environment.
fn msg_command(arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_yuna"));
    command
        .arg("msg")
        .args(arguments)
        .env_remove("YUNA_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_RUNTIME_DIR")
        .stdin(Stdio::null());
    command
}

/// What `output` printed on standard output, as JSON, and on standard error.
fn printed(output: &Output) -> (Value, String) {
    let reply = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "not JSON: {:?}",
            String::from_utf8_lossy(&output.stdout).into_owned()
        )
    });
    (reply, String::from_utf8_lossy(&output.stderr).into_owned())
}

/// A connection of the story's own to an IPC socket: a request, then its reply.
struct Asker {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Asker {
    fn connect(socket: &Path) -> Asker {
        let stream = UnixStream::connect(socket).expect("the IPC socket accepts a connection");
        stream
            .set_read_timeout(Some(PATIENCE))
            .expect("a read's time limit");
        Asker {
            reader: BufReader::new(stream.try_clone().expect("a copy of the connection")),
            writer: stream,
        }
    }

    /// Sends `request`, one line, and reads its reply.
    fn ask(&mut self, request: &str) -> Value {
        writeln!(self.writer, "{request}").expect("the request is sent");
        self.reply()
    }

    /// Reads one reply.
    fn reply(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("a reply");
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("not a JSON reply: {line:?}"))
    }

    /// Whether Yuna closed the connection: nothing more comes.
    fn closed(&mut self) -> bool {
        let mut rest = Vec::new();
        match self.reader.read_to_end(&mut rest) {
            Ok(_) => rest.is_empty(),
            // Yuna closed it with what the story sent still unread.
            Err(error) => error.kind() == io::ErrorKind::ConnectionReset,
        }
    }
}

/// A window's place's size, once it has one.
fn size_of(window: &Value) -> Option<(f64, f64)> {
    let place = window.get("place")?;
    Some((place["width"].as_f64()?, place["height"].as_f64()?))
}

/// A window's place's top-left corner.
fn corner_of(window: &Value) -> (Value, Value) {
    (window["place"]["x"].clone(), window["place"]["y"].clone())
}

/// Opens a window on `yuna`'s seat, drawn at the size it is told, or at `size` when it may choose
/// its own.
fn open_window(yuna: &Yuna, size: (i32, i32)) -> (Client, usize) {
    let mut client = Client::connect_to_process(&yuna.wayland);
    let window = client.create_window();
    client.commit(window);
    client.roundtrip_with_process();
    let told = client
        .window(window)
        .configures
        .last()
        .expect("a first configure")
        .clone();
    let (width, height) = match (told.width, told.height) {
        (0, _) | (_, 0) => size,
        told => told,
    };
    client.ack(window);
    client.attach(window, width, height, RED);
    client.commit(window);
    client.roundtrip_with_process();
    (client, window)
}

/// SlimeEngine's `resized` check, ADR-0183's story, through `yuna msg`: under `--floating`, a
/// window opened at 320 × 240 is found by `yuna msg --json windows` and given 640 × 480 by
/// `yuna msg request`. Its client is told 640 × 480, acknowledges it and commits that size, and
/// `yuna msg` gives the window that size, its top-left corner kept.
#[test]
fn slime_engines_resized_through_yuna_msg() {
    let yuna = Yuna::start("resized", &["--floating", "--output", "1024x640@60,1"], &[]);
    let (mut client, w) = open_window(&yuna, (320, 240));
    assert_eq!(
        (
            client.window(w).configures[0].width,
            client.window(w).configures[0].height
        ),
        (0, 0),
        "a floating window chooses its size"
    );
    let window = yuna.wait_for("the window at 320 × 240", || {
        let windows = yuna.windows();
        windows
            .into_iter()
            .find(|window| size_of(window) == Some((320.0, 240.0)))
    });
    let id = window["id"].as_u64().expect("its id");
    let corner = corner_of(&window);
    let configures = client.window(w).configures.len();

    let request =
        format!(r#"{{"kind":"set_floating_size","window":{id},"width":640,"height":480}}"#);
    let resized = yuna.msg(&["request", &request]);
    let (reply, said) = printed(&resized);
    assert_eq!(resized.status.code(), Some(0), "{reply} {said}");
    assert_eq!(reply, json!({ "ok": {} }));
    assert_reply_held("command", &reply);

    // A configure sent before the command, its activation's, may come first.
    let told = loop {
        let asked = client.window(w).configures[configures..]
            .iter()
            .find(|configure| (configure.width, configure.height) == (640, 480))
            .cloned();
        match asked {
            Some(told) => break told,
            None => client.wait_for_process(),
        }
    };
    client.ack_serial(w, told.serial);
    client.attach(w, 640, 480, RED);
    client.commit(w);
    client.roundtrip_with_process();
    let resized = yuna.wait_for("the window at 640 × 480", || {
        let windows = yuna.windows();
        windows
            .into_iter()
            .find(|window| size_of(window) == Some((640.0, 480.0)))
    });
    assert_eq!(resized["id"], json!(id));
    assert_eq!(corner_of(&resized), corner, "its top-left corner is kept");
    let mut asker = Asker::connect(&yuna.socket);
    assert_reply_held("windows", &asker.ask(r#"{"kind":"windows"}"#));
    drop(client);
    yuna.stop();
}

/// uwui's queries, on the default output, 3840 × 2160 at 240 Hz: `yuna msg --json outputs` gives
/// its rate, 240,000 mHz, and `yuna msg --json windows` each window's id and pid, through
/// `YUNA_SOCKET` as through `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR`. The other reads answer as
/// the contract holds them, pages of one window follow `next`, and text gives a line for each
/// window.
#[test]
fn uwuis_queries_give_the_outputs_rate_and_each_windows_id_and_pid() {
    let yuna = Yuna::start("uwui", &[], &[]);
    let outputs = yuna.msg_json(&["outputs"]);
    assert_reply_held("outputs", &outputs);
    assert_eq!(outputs["ok"]["outputs"][0]["refresh_mhz"], json!(240_000));
    assert_eq!(
        outputs["ok"]["outputs"].as_array().map(Vec::len),
        Some(1),
        "{outputs}"
    );

    let (first, _) = open_window(&yuna, (640, 480));
    let (second, _) = open_window(&yuna, (640, 480));
    let windows = yuna.wait_for("two windows", || {
        let windows = yuna.windows();
        (windows.len() == 2).then_some(windows)
    });
    for window in &windows {
        assert!(window["id"].is_u64(), "{window}");
        assert_eq!(window["pid"], json!(std::process::id()), "{window}");
    }
    let ids: Vec<Value> = windows.iter().map(|window| window["id"].clone()).collect();

    let runtime = yuna.folder.join("runtime");
    let wayland = yuna
        .wayland
        .file_name()
        .expect("the Wayland socket's name")
        .to_owned();
    let beside = msg_command(&["--json", "windows"])
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("WAYLAND_DISPLAY", &wayland)
        .output()
        .expect("yuna msg runs");
    assert!(beside.status.success(), "{beside:?}");
    let (found, _) = printed(&beside);
    let found: Vec<Value> = found
        .as_array()
        .expect("an array")
        .iter()
        .map(|window| window["id"].clone())
        .collect();
    assert_eq!(found, ids);

    let mut asker = Asker::connect(&yuna.socket);
    let version = asker.ask(r#"{"kind":"version"}"#);
    assert_reply_held("version", &version);
    assert_eq!(
        version,
        json!({ "ok": { "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL } })
    );
    let focused = asker.ask(r#"{"kind":"focused"}"#);
    assert_reply_held("focused", &focused);
    assert!(ids.contains(&focused["ok"]["window"]["id"]), "{focused}");
    let workspaces = asker.ask(r#"{"kind":"workspaces"}"#);
    assert_reply_held("workspaces", &workspaces);
    let held: Vec<Value> = workspaces["ok"]["outputs"][0]["workspaces"]
        .as_array()
        .expect("the output's workspaces")
        .iter()
        .flat_map(|workspace| workspace["windows"].as_array().cloned().unwrap_or_default())
        .collect();
    assert_eq!(held.len(), 2, "{workspaces}");
    let page = asker.ask(r#"{"kind":"windows","limit":1}"#);
    assert_reply_held("windows", &page);
    assert_eq!(page["ok"]["windows"][0]["id"], ids[0]);
    assert_eq!(page["ok"]["next"], ids[0], "more windows follow");
    let last = asker.ask(&format!(
        r#"{{"kind":"windows","limit":1,"after":{}}}"#,
        ids[0]
    ));
    assert_reply_held("windows", &last);
    assert_eq!(last["ok"]["windows"][0]["id"], ids[1]);
    assert_eq!(last["ok"]["next"], Value::Null, "the last page");

    let text = yuna.msg(&["windows"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.starts_with(&format!("window {}: ", ids[0])), "{text}");
    let text = yuna.msg(&["outputs"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.contains("3840x2160 at 240 Hz, scale 1.5"), "{text}");
    drop((first, second));
    yuna.stop();
}

/// Pluto's count: with one client window, `yuna msg --json windows` lists exactly one window with
/// a pid. `yuna msg windows` into a pipe its reader closed ends quietly, its answer given.
#[test]
fn plutos_count_lists_one_window_with_a_pid() {
    let yuna = Yuna::start("pluto", &["--output", "1920x1080@60,1"], &[]);
    let (client, _) = open_window(&yuna, (640, 480));
    let windows = yuna.wait_for("the window", || {
        let windows = yuna.windows();
        (!windows.is_empty()).then_some(windows)
    });
    let with_a_pid = windows
        .iter()
        .filter(|window| window["pid"].is_number())
        .count();
    assert_eq!((windows.len(), with_a_pid), (1, 1), "{windows:?}");

    let (reader, writer) = io::pipe().expect("a pipe");
    drop(reader);
    let closed = msg_command(&["windows"])
        .env("YUNA_SOCKET", &yuna.socket)
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .expect("yuna msg runs");
    let said = String::from_utf8_lossy(&closed.stderr);
    assert_eq!(closed.status.code(), Some(0), "{said}");
    assert!(!said.contains("panicked"), "{said}");
    drop(client);
    yuna.stop();
}

/// A broken or hostile client is told why and served on, or closed alone: malformed JSON, an
/// unknown field, a missing one, a value out of range; a kind Yuna does not know, refused, `yuna
/// msg` saying both protocols are the same; a command refused; a line the input ends inside,
/// told after the lines before it, then closed; a line past 1 MiB, told and closed; a connection
/// past the 64th, told and closed, `yuna msg` saying so. The first connection is served to the
/// end, and its pid was logged.
#[test]
fn a_broken_or_hostile_client_is_told_and_ends_no_other() {
    let yuna = Yuna::start(
        "hostile",
        &["--output", "1920x1080@60,1"],
        &[("YUNA_LOG", "debug")],
    );
    let mut first = Asker::connect(&yuna.socket);
    let version = first.ask(r#"{"kind":"version"}"#);
    assert_reply_held("version", &version);
    assert_eq!(version["ok"]["protocol"], json!(PROTOCOL));
    let pid = format!("pid={}", std::process::id());
    yuna.wait_for("the connection's pid in the log", || {
        let log = fs::read_to_string(&yuna.log).unwrap_or_default();
        log.lines()
            .any(|line| {
                line.contains("a program connected to the IPC socket") && line.contains(&pid)
            })
            .then_some(())
    });

    let mut broken = Asker::connect(&yuna.socket);
    for (line, reason) in [
        ("not json", "malformed"),
        (r#"{"kind":"version"} {"kind":"version"}"#, "malformed"),
        (r#"{"kind":"version","extra":1}"#, "unknown_field"),
        (r#"{"kind":"focus_window"}"#, "missing_field"),
        (r#"{"kind":"windows","limit":0}"#, "invalid_value"),
    ] {
        let reply = broken.ask(line);
        assert_eq!(reply["error"]["reason"], json!(reason), "{line}: {reply}");
        assert_reply_held("error", &reply);
    }
    assert!(broken.ask(r#"{"kind":"version"}"#)["ok"].is_object());

    let unknown = yuna.msg(&["request", r#"{"kind":"frobnicate","window":1}"#]);
    let (reply, said) = printed(&unknown);
    assert_eq!(unknown.status.code(), Some(1), "{said}");
    assert_eq!(reply["refused"]["reason"], json!("unknown_command"));
    assert_reply_held("refused", &reply);
    assert!(said.contains("neither knows this request"), "{said}");

    let refused = yuna.msg(&["request", r#"{"kind":"close_window","window":99}"#]);
    let (reply, said) = printed(&refused);
    assert_eq!(refused.status.code(), Some(1), "{said}");
    assert_eq!(
        reply,
        json!({ "refused": {
            "reason": "window_not_on_seat", "window": 99, "seat": 2,
            "message": "no window 99 on seat 2",
        }})
    );
    assert_reply_held("refused", &reply);
    assert!(said.contains("no window 99 on seat 2"), "{said}");

    let mut cut = Asker::connect(&yuna.socket);
    cut.writer
        .write_all(b"{\"kind\":\"version\"}\n{\"kind\":\"version\"}")
        .expect("a line, then a line cut");
    cut.writer
        .shutdown(Shutdown::Write)
        .expect("the input ends");
    assert!(cut.reply()["ok"].is_object(), "the whole line is answered");
    let reply = cut.reply();
    assert_eq!(
        reply,
        json!({ "error": { "reason": "malformed", "message": "the input ended inside a line" } })
    );
    assert_reply_held("error", &reply);
    assert!(cut.closed(), "a connection whose input ended is closed");

    let mut long = Asker::connect(&yuna.socket);
    let mut sending = long.writer.try_clone().expect("a copy of the connection");
    // Its writes stop once Yuna closes the connection.
    let sender = std::thread::spawn(move || {
        let _ = sending.write_all(&vec![b' '; MAX_LINE + 2]);
    });
    let reply = long.reply();
    assert_eq!(reply["error"]["reason"], json!("line_too_long"), "{reply}");
    assert_reply_held("error", &reply);
    assert!(long.closed(), "a line past the bound closes its connection");
    sender.join().expect("the sender");

    let mut open = vec![first, broken];
    while open.len() < MAX_CONNECTIONS {
        let mut another = Asker::connect(&yuna.socket);
        assert!(another.ask(r#"{"kind":"version"}"#)["ok"].is_object());
        open.push(another);
    }
    let mut extra = Asker::connect(&yuna.socket);
    let reply = extra.reply();
    assert_eq!(reply["error"]["reason"], json!("too_many_connections"));
    assert_reply_held("error", &reply);
    assert!(extra.closed(), "the connection past the bound is closed");
    let past = yuna.msg(&["version"]);
    let said = String::from_utf8_lossy(&past.stderr);
    assert_eq!(past.status.code(), Some(1), "{said}");
    assert!(
        said.contains(&format!(
            "Yuna refused the connection: Yuna serves {MAX_CONNECTIONS} connections"
        )),
        "{said}"
    );
    assert!(!said.contains("could not read the request"), "{said}");

    drop(open.pop());
    yuna.wait_for("a place freed for a new connection", || {
        let mut another = Asker::connect(&yuna.socket);
        let _ = writeln!(another.writer, r#"{{"kind":"version"}}"#);
        another.reply()["ok"].is_object().then_some(())
    });
    let mut first = open.swap_remove(0);
    assert!(
        first.ask(r#"{"kind":"version"}"#)["ok"].is_object(),
        "the first connection is served to the end"
    );
    drop(open);
    yuna.stop();
}

/// `yuna msg` says whose protocol is the older when Yuna does not know a request: here a Yuna
/// that answers revision 0, older than `yuna msg`'s. A debug build's Yuna alone answers another
/// revision than its own, the one `PROTOCOL_VARIABLE` gives.
#[cfg(debug_assertions)]
#[test]
fn yuna_msg_names_a_yuna_older_than_itself() {
    let yuna = Yuna::start(
        "older",
        &["--output", "1920x1080@60,1"],
        &[(yuna::ipc::PROTOCOL_VARIABLE, "0")],
    );
    let mut asker = Asker::connect(&yuna.socket);
    let version = asker.ask(r#"{"kind":"version"}"#);
    assert_reply_held("version", &version);
    assert_eq!(version["ok"]["protocol"], json!(0));
    let unknown = yuna.msg(&["request", r#"{"kind":"frobnicate","window":1}"#]);
    let (reply, said) = printed(&unknown);
    assert_eq!(unknown.status.code(), Some(1), "{said}");
    assert_eq!(reply["refused"]["reason"], json!("unknown_command"));
    assert!(said.contains("older than yuna msg's"), "{said}");
    drop(asker);
    yuna.stop();
}

/// `yuna msg windows` says whose protocol is the older when a page cannot be read, as for any
/// reply: a line that is not JSON, and an `ok` page that lists no windows. It asks `version`
/// after the page, and exits 2; with `--json`, it prints the page as it came. Yuna here is the
/// story's own socket, which answers what the story chose: revision 2, newer than `yuna msg`'s.
#[test]
fn yuna_msg_compares_the_protocols_when_a_page_cannot_be_read() {
    let folder = fresh_folder("socket-unreadable-page");
    let socket = folder.join("yuna-1");
    let listener = UnixListener::bind(&socket).expect("a socket of the story's");
    let version = json!({ "ok": { "version": "9.9.9", "protocol": PROTOCOL + 1 } }).to_string();
    for (page, why) in [
        ("not json", "Yuna's reply cannot be read"),
        (
            r#"{"ok":{"next":null}}"#,
            "Yuna's page of windows lists none",
        ),
    ] {
        let listening = listener.try_clone().expect("a copy of the socket");
        let answers = [page.to_owned(), version.clone()];
        let server = std::thread::spawn(move || {
            let (stream, _) = listening.accept().expect("yuna msg connects");
            stream
                .set_read_timeout(Some(PATIENCE))
                .expect("a read's time limit");
            let mut reader = BufReader::new(stream.try_clone().expect("a copy"));
            let mut writer = stream;
            let mut asked = Vec::new();
            for answer in answers {
                let mut line = String::new();
                reader.read_line(&mut line).expect("a request");
                asked.push(serde_json::from_str::<Value>(&line).expect("a JSON request"));
                writeln!(writer, "{answer}").expect("the answer is sent");
            }
            asked
        });
        let output = msg_command(&["--json", "windows"])
            .env("YUNA_SOCKET", &socket)
            .output()
            .expect("yuna msg runs");
        let asked = server.join().expect("the story's socket");
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{page}: {said}");
        assert_eq!(
            asked,
            [json!({ "kind": "windows" }), json!({ "kind": "version" })],
            "{page}"
        );
        assert!(said.contains(why), "{page}: {said}");
        assert!(said.contains("newer than yuna msg's"), "{page}: {said}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{page}\n"));
    }
    let _ = fs::remove_dir_all(&folder);
}

/// A Yuna in a PID namespace of its own, as in a container, serves a program outside it: the
/// kernel gives that peer's pid as 0, none in Yuna's namespace, and its connection is served all
/// the same, its user checked, no pid logged. Skipped, with why, where no user namespace can be
/// made; a failure there where namespaces are required.
#[test]
fn a_yuna_in_a_pid_namespace_of_its_own_serves_a_program_outside_it() {
    let unshare = std::env::var_os("YUNA_UNSHARE").unwrap_or_else(|| OsString::from("unshare"));
    let wrapper: Vec<OsString> = [
        unshare,
        "--user".into(),
        "--map-current-user".into(),
        "--pid".into(),
        "--fork".into(),
        "--kill-child".into(),
    ]
    .into();
    if !unshare_works(&wrapper) {
        return;
    }
    let yuna = Yuna::start_in(
        fresh_folder("socket-namespace"),
        &wrapper,
        &["--output", "1920x1080@60,1"],
        &[("YUNA_LOG", "debug")],
    );
    let version = yuna.msg_json(&["version"]);
    assert_reply_held("version", &version);
    assert_eq!(version["ok"]["protocol"], json!(PROTOCOL));
    let windows = yuna.msg(&["windows"]);
    assert_eq!(
        windows.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&windows.stderr)
    );
    let connected = yuna.wait_for("both connections in the log", || {
        let log = fs::read_to_string(&yuna.log).unwrap_or_default();
        let connected: Vec<String> = log
            .lines()
            .filter(|line| line.contains("a program connected to the IPC socket"))
            .map(str::to_owned)
            .collect();
        (connected.len() == 2).then_some(connected)
    });
    for line in connected {
        assert!(
            !line.contains("pid="),
            "a pid outside Yuna's namespace: {line}"
        );
    }
    yuna.stop();
}

/// A socket file left at `yuna-1` by a killed Yuna is the next one's, which holds `wayland-1`'s
/// lock: it starts and listens there. Any other file there is left as it is, and Yuna stops,
/// saying why, rather than lose it.
#[test]
fn a_socket_a_killed_yuna_left_is_taken_and_another_file_left() {
    let folder = fresh_folder("socket-left");
    let runtime = folder.join("runtime");
    DirBuilder::new()
        .mode(0o700)
        .create(&runtime)
        .expect("a runtime folder");
    let left = runtime.join("yuna-1");
    drop(UnixListener::bind(&left).expect("a socket like a killed Yuna's"));
    assert!(left.exists());
    let yuna = Yuna::start_in(folder, &[], &["--output", "1920x1080@60,1"], &[]);
    assert_eq!(yuna.socket, left);
    let mut asker = Asker::connect(&yuna.socket);
    assert!(asker.ask(r#"{"kind":"version"}"#)["ok"].is_object());
    drop(asker);
    yuna.stop();

    let folder = fresh_folder("socket-not-left");
    let runtime = folder.join("runtime");
    DirBuilder::new()
        .mode(0o700)
        .create(&runtime)
        .expect("a runtime folder");
    let not_a_socket = runtime.join("yuna-1");
    fs::write(&not_a_socket, "the user's").expect("a file in the way");
    let (mut child, lines_printed) = spawn(&folder, &[], &["--output", "1920x1080@60,1"], &[]);
    let lines = lines_printed.recv_timeout(PATIENCE).unwrap_or_default();
    let status = child.wait().expect("yuna ends");
    let log = fs::read_to_string(folder.join("yuna.log")).unwrap_or_default();
    assert_eq!(status.code(), Some(1), "{lines:?}\n{log}");
    assert!(lines.is_empty(), "nothing printed: {lines:?}");
    assert!(log.contains("exists and is not a socket"), "{log}");
    assert_eq!(
        fs::read_to_string(&not_a_socket).expect("the file is kept"),
        "the user's"
    );
    let _ = fs::remove_dir_all(&folder);
}

/// `yuna msg` guesses no socket: without `YUNA_SOCKET`, and without `WAYLAND_DISPLAY` naming a
/// `wayland-N` in `XDG_RUNTIME_DIR`, it refuses, exit 2, and connects nowhere, though a socket
/// waits where a guess would look. A socket that does not exist is a connection that failed.
#[test]
fn yuna_msg_guesses_no_socket() {
    let folder = fresh_folder("socket-guess");
    let runtime = folder.join("runtime");
    DirBuilder::new()
        .mode(0o700)
        .create(&runtime)
        .expect("a runtime folder");
    let waiting = UnixListener::bind(runtime.join("yuna-1")).expect("a socket");
    waiting.set_nonblocking(true).expect("non-blocking");
    let cases: [&[(&str, &Path)]; 4] = [
        &[],
        &[("XDG_RUNTIME_DIR", &runtime)],
        &[
            ("XDG_RUNTIME_DIR", &runtime),
            ("WAYLAND_DISPLAY", Path::new("sway-1")),
        ],
        &[("WAYLAND_DISPLAY", Path::new("wayland-1"))],
    ];
    for variables in cases {
        let output = msg_command(&["version"])
            .envs(variables.iter().map(|(name, value)| (*name, *value)))
            .output()
            .expect("yuna msg runs");
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{variables:?}: {said}");
        assert!(said.starts_with("yuna msg: "), "{variables:?}: {said}");
        assert!(output.stdout.is_empty());
    }
    assert_eq!(
        waiting.accept().map(|_| ()).map_err(|error| error.kind()),
        Err(io::ErrorKind::WouldBlock),
        "nothing connected"
    );
    let output = msg_command(&["version"])
        .env("YUNA_SOCKET", runtime.join("yuna-9"))
        .output()
        .expect("yuna msg runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot connect"));
    let _ = fs::remove_dir_all(&folder);
}

/// At rest, the socket wakes nothing: an idle connection is never polled, and a connection its
/// peer closed leaves no source behind, which a socket at its end would make ready at every
/// round. The server runs in the story's own process, its rounds as `Compositor::run_until` runs
/// them, so that each wake is counted.
#[test]
fn an_idle_or_closed_connection_wakes_nothing() {
    let folder = fresh_folder("socket-rest");
    let mut compositor = manual_compositor();
    let seat = compositor.add_seat().expect("an agent's seat");
    let mut server = yuna::ipc::Server::listen(&compositor, seat, &folder, OsStr::new("wayland-1"))
        .expect("the socket listens");
    assert_eq!(server.path(), folder.join("yuna-1"));
    let mut rounds = |compositor: &mut yuna::Compositor, count: usize| {
        let before = compositor.rest_counts();
        for _ in 0..count {
            compositor.dispatch(Some(Duration::ZERO)).expect("a round");
            server.serve(compositor);
        }
        compositor.rest_counts().since(&before)
    };
    let mut asker = Asker::connect(&folder.join("yuna-1"));
    writeln!(asker.writer, r#"{{"kind":"version"}}"#).expect("the request is sent");
    // One round accepts it, the next reads and answers it.
    let served = rounds(&mut compositor, 4);
    assert!(served.whole.wakes_by(Source::IpcSocket) >= 2, "{served:?}");
    assert!(asker.reply()["ok"].is_object());

    let idle = rounds(&mut compositor, 8);
    assert_eq!(idle.woke, 0, "an idle connection wakes nothing: {idle:?}");

    asker
        .writer
        .shutdown(Shutdown::Both)
        .expect("the connection is shut");
    let closing = rounds(&mut compositor, 2);
    assert_eq!(closing.whole.wakes_by(Source::IpcSocket), 1, "{closing:?}");
    let closed = rounds(&mut compositor, 8);
    assert_eq!(
        closed.woke, 0,
        "a closed connection leaves nothing: {closed:?}"
    );
    drop(server);
    assert!(
        !folder.join("yuna-1").exists(),
        "the socket's file goes with it"
    );
    let _ = fs::remove_dir_all(&folder);
}

/// The output commands answer through the socket as the contract holds them: `add_output` the
/// output it added, `configure_output` the output it changed, its VRR range kept through a change
/// of rate, `remove_output` nothing. On an agent's seat, an output past the bound on its side is
/// refused with the reason and its data.
#[test]
fn the_output_commands_answer_the_output_they_made_or_changed() {
    let yuna = Yuna::start("outputs", &["--output", "1920x1080@60,1"], &[]);
    let mut asker = Asker::connect(&yuna.socket);
    let added = asker.ask(
        r#"{"kind":"add_output","width":1280,"height":720,"rate":120.0,"scale":1.0,"vrr_min":48.0,"hdr":true}"#,
    );
    assert_reply_held("add_output", &added);
    let output = &added["ok"]["output"];
    assert_eq!(
        [
            &output["width"],
            &output["height"],
            &output["refresh_mhz"],
            &output["hdr"]
        ],
        [
            &json!(1280),
            &json!(720),
            &json!(120_000),
            &json!("PG32UCDM")
        ],
        "{added}"
    );
    let id = output["id"].as_u64().expect("its id");

    let configured = asker.ask(&format!(
        r#"{{"kind":"configure_output","output":{id},"rate":100.0}}"#
    ));
    assert_reply_held("configure_output", &configured);
    assert_eq!(configured["ok"]["output"]["refresh_mhz"], json!(100_000));
    assert_eq!(
        configured["ok"]["output"]["vrr"],
        json!({ "min": 48.0, "max": 100.0 })
    );

    let too_wide = asker.ask(r#"{"kind":"add_output","width":8193,"height":1}"#);
    assert_reply_held("refused", &too_wide);
    assert_eq!(
        too_wide["refused"],
        json!({
            "reason": "output_side_past_bound", "width": 8193, "height": 1, "most": 8192,
            "message": "an output's side is 8192 pixels at most: 8193 × 1 was asked",
        })
    );

    let removed = asker.ask(&format!(r#"{{"kind":"remove_output","output":{id}}}"#));
    assert_eq!(removed, json!({ "ok": {} }));
    assert_reply_held("command", &removed);
    let outputs = yuna.msg_json(&["outputs"]);
    assert_eq!(
        outputs["ok"]["outputs"].as_array().map(Vec::len),
        Some(1),
        "{outputs}"
    );
    drop(asker);
    yuna.stop();
}
