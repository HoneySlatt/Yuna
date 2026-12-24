//! The IPC socket's subscription, `yuna msg subscribe` and `yuna msg wait-window`
//! ([ADR-0182](../../../../../docs/adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)).
//!
//! In the story's own process, on the manual clock, the socket served as `Compositor::run_until`
//! serves it ([`Bench`]): the oracle on the wire, a written sequence, then random ones, each
//! subscriber's messages folded into outputs, workspaces, focus and windows and compared with the
//! reads of another connection after each step; a subscriber that never reads while more than
//! the log's 1,024 events pass, told its exact `missed`, Yuna at rest meanwhile; the state of
//! 10,000 windows in pages, each describing its own windows alone; windows changed, closed and
//! opened between two pages, told by the page alone; a page that waits for the arrangement
//! pending; a subscriber that sends more, or leaves. Against `yuna --headless --agent-seat` run
//! as a process: Pluto's window opening with its application id, through `yuna msg subscribe`,
//! and `yuna msg wait-window` found at once, found when the window opens, and timed out. Every
//! message a story reads matches the contract file's shapes (`socket_contract.rs`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::process::ChildStdout;

use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};
use socket_contract::assert_message_held;
use yuna::{ClockMode, Compositor, Config, MAX_WINDOWS, MAX_WINDOWS_PER_CLIENT, OutputMode};
use yuna_types::SeatId;

use super::*;

/// The output of a bench's seat: small, so that llvmpipe draws it fast.
fn small_output() -> OutputMode {
    OutputMode::new(640, 360, 60.0, 1.0).expect("a valid mode")
}

/// A compositor of the story's own on the manual clock, an agent's seat with one output, as
/// `yuna --headless --agent-seat` has, and its IPC socket served in the story's process, each
/// round as `Compositor::run_until` serves it.
struct Bench {
    compositor: Compositor,
    server: yuna::ipc::Server,
    seat: SeatId,
    folder: PathBuf,
}

impl Bench {
    fn new(name: &str) -> Bench {
        let folder = fresh_folder(&format!("subscribe-{name}"));
        let mut compositor = Compositor::new(Config {
            outputs: Vec::new(),
            clock: ClockMode::Manual,
            listen: false,
            ..Config::default()
        })
        .expect("the compositor starts");
        let seat = compositor.add_seat().expect("an agent's seat");
        compositor
            .add_output(seat, small_output())
            .expect("its output");
        let server = yuna::ipc::Server::listen(&compositor, seat, &folder, OsStr::new("wayland-1"))
            .expect("the socket listens");
        Bench {
            compositor,
            server,
            seat,
            folder,
        }
    }

    fn connect(&self) -> Wire {
        Wire::connect(self.server.path())
    }

    /// One round, as `Compositor::run_until` runs it: what came is handled, then the socket
    /// served.
    fn round(&mut self) {
        self.compositor
            .dispatch(Some(Duration::ZERO))
            .expect("a round");
        self.server.serve(&mut self.compositor);
    }

    /// Time moves by `millis` on the manual clock, its deadlines running, then the socket is
    /// served.
    fn advance(&mut self, millis: u64) {
        self.compositor
            .advance(Duration::from_millis(millis))
            .expect("the manual clock moves");
        self.server.serve(&mut self.compositor);
    }

    /// Rounds and refreshes until no arrangement is pending, so that every place is told.
    fn settle(&mut self) {
        for _ in 0..50 {
            self.round();
            self.advance(20);
            if !self.compositor.arrangement_pending() {
                self.round();
                return;
            }
        }
        panic!("an arrangement stays pending");
    }

    /// Sends `request` on `wire` and serves rounds until its reply comes, which must match the
    /// contract's example of `kind`'s reply.
    fn ask(&mut self, wire: &mut Wire, kind: &str, request: &Value) -> Value {
        wire.send(&request.to_string());
        for _ in 0..1_000 {
            self.round();
            if let Some(reply) = wire.next() {
                assert_reply_held(kind, &reply);
                return reply;
            }
        }
        panic!("no reply to {request}");
    }

    /// Serves rounds while `wire`, a subscriber, gets messages, until three rounds bring none:
    /// what it got, each matching the contract. A connection is accepted in one round and read in
    /// the next.
    fn drain(&mut self, wire: &mut Wire) -> Vec<Value> {
        let mut read = Vec::new();
        let mut quiet = 0;
        for _ in 0..1_000 {
            self.round();
            let before = read.len();
            while let Some(message) = wire.next() {
                assert_message_held(&message);
                read.push(message);
            }
            quiet = if read.len() == before { quiet + 1 } else { 0 };
            if quiet == 3 {
                return read;
            }
        }
        panic!("the stream never stops");
    }

    /// Every window, as pages of `windows` give them on `wire`.
    fn windows(&mut self, wire: &mut Wire) -> Vec<Value> {
        let mut windows = Vec::new();
        let mut request = json!({ "kind": "windows" });
        loop {
            let page = self.ask(wire, "windows", &request);
            windows.extend(
                page["ok"]["windows"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
            match page["ok"]["next"].as_u64() {
                Some(next) => request["after"] = json!(next),
                None => return windows,
            }
        }
    }

    /// What the reads give now on `wire`: the outputs, the workspaces, the focus and every
    /// window.
    fn reads(&mut self, wire: &mut Wire) -> Reads {
        let outputs = self.ask(wire, "outputs", &json!({ "kind": "outputs" }));
        let workspaces = self.ask(wire, "workspaces", &json!({ "kind": "workspaces" }));
        let focused = self.ask(wire, "focused", &json!({ "kind": "focused" }));
        Reads {
            outputs: outputs["ok"]["outputs"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            workspaces: workspaces["ok"]["outputs"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            focused: focused["ok"]["window"]["id"].as_u64(),
            windows: self.windows(wire),
        }
    }

    /// Opens a window of `client` with `app_id` and `title`, mapped at 64 × 48.
    fn open(&mut self, client: &mut Client, app_id: &str, title: &str) -> usize {
        let window = client.create_window();
        client.set_app_id_and_title(window, app_id, title);
        client.commit(window);
        client.roundtrip(&mut self.compositor);
        client.ack(window);
        client.attach(window, 64, 48, RED);
        client.commit(window);
        client.roundtrip(&mut self.compositor);
        window
    }

    /// Opens `count` windows of a new client, [`MAX_WINDOWS_PER_CLIENT`] at most, mapped at
    /// 1 × 1, titled `prefix` and their number from 0, in that order: the client, and each
    /// window's index in it.
    fn open_many(&mut self, count: usize, prefix: &str) -> (Client, Vec<usize>) {
        let mut client = Client::connect_to(&mut self.compositor, self.seat);
        let windows: Vec<usize> = (0..count)
            .map(|made| {
                let window = client.create_window();
                client.set_app_id_and_title(window, "org.example.Many", &format!("{prefix}{made}"));
                client.commit(window);
                if made % 500 == 499 {
                    client.roundtrip(&mut self.compositor);
                }
                window
            })
            .collect();
        client.roundtrip(&mut self.compositor);
        for (made, &window) in windows.iter().enumerate() {
            client.ack(window);
            client.attach(window, 1, 1, RED);
            client.commit(window);
            if made % 500 == 499 {
                client.roundtrip(&mut self.compositor);
            }
        }
        client.roundtrip(&mut self.compositor);
        (client, windows)
    }

    /// Serves rounds until `wire`, which subscribed, was sent its first bytes: its state was read,
    /// at the log's newest event, and queued. Nothing more is served.
    fn until_state_sent(&mut self, wire: &mut Wire) {
        for _ in 0..1_000 {
            self.round();
            wire.read();
            if !wire.partial.is_empty() || !wire.lines.is_empty() {
                return;
            }
        }
        panic!("no state was sent");
    }

    /// Sends `command`, a request of a command, on `wire`, and serves rounds until Yuna applies
    /// it.
    fn command(&mut self, wire: &mut Wire, command: &Value) {
        let reply = self.ask(wire, "command", command);
        assert!(reply["ok"].is_object(), "{command} refused: {reply}");
    }
}

/// 1,100 windows of two clients, on workspace `home`, which is then hidden, `shown` shown in its
/// place: so that an arrangement moves none of them, nor tells them placed. The first 1,024 make
/// the state's page, the 76 others a second page. Gives the clients, the first's 1,000 windows
/// titled `a0`…, the second's 100 `b0`…, each with their indices; every window's id, by title;
/// and the id of the state's last window.
struct ManyWindows {
    first: (Client, Vec<usize>),
    second: (Client, Vec<usize>),
    ids: BTreeMap<String, u64>,
    state_last: u64,
}

impl ManyWindows {
    fn open(bench: &mut Bench, reader: &mut Wire) -> ManyWindows {
        for command in [
            json!({ "kind": "add_workspace", "name": "home" }),
            json!({ "kind": "focus_workspace", "name": "home" }),
        ] {
            bench.command(reader, &command);
        }
        let first = bench.open_many(MAX_WINDOWS_PER_CLIENT, "a");
        let second = bench.open_many(100, "b");
        bench.settle();
        for command in [
            json!({ "kind": "add_workspace", "name": "shown" }),
            json!({ "kind": "focus_workspace", "name": "shown" }),
        ] {
            bench.command(reader, &command);
        }
        bench.settle();
        let windows = bench.windows(reader);
        assert_eq!(windows.len(), MAX_WINDOWS_PER_CLIENT + 100);
        assert!(
            windows
                .iter()
                .all(|window| window["workspace"] == "home" && window["place"].is_null()),
            "every window rests hidden on home"
        );
        let ids: BTreeMap<String, u64> = windows
            .iter()
            .map(|window| {
                let title = window["title"].as_str().expect("a title").to_owned();
                (title, window["id"].as_u64().expect("an id"))
            })
            .collect();
        let state_last = windows[yuna::ipc::MAX_WINDOWS_PER_PAGE - 1]["id"]
            .as_u64()
            .expect("an id");
        ManyWindows {
            first,
            second,
            ids,
            state_last,
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A connection of the story's own to a bench's socket, read without waiting.
struct Wire {
    stream: UnixStream,
    partial: Vec<u8>,
    lines: VecDeque<Value>,
    /// Whether Yuna closed it.
    closed: bool,
}

impl Drop for Wire {
    /// Shuts the connection down, so that Yuna sees it leave at its next round, as the test
    /// [`Client`]'s own drop does: a plain close would not end it while a process another test
    /// forked, between its fork and its exec, holds a copy of its descriptor.
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Wire {
    fn connect(socket: &Path) -> Wire {
        let stream = UnixStream::connect(socket).expect("the IPC socket accepts a connection");
        stream.set_nonblocking(true).expect("non-blocking");
        Wire {
            stream,
            partial: Vec::new(),
            lines: VecDeque::new(),
            closed: false,
        }
    }

    /// Sends `request`, a line.
    fn send(&mut self, request: &str) {
        self.stream
            .write_all(format!("{request}\n").as_bytes())
            .expect("a short request is sent at once");
    }

    /// Reads what came, without waiting, into its lines.
    fn read(&mut self) {
        let mut buffer = [0; 64 * 1024];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(read) => self.partial.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {
                    self.closed = true;
                    break;
                }
                Err(error) => panic!("the connection fails: {error}"),
            }
        }
        while let Some(end) = self.partial.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            let value = serde_json::from_slice(&line[..end])
                .unwrap_or_else(|_| panic!("not JSON: {:?}", String::from_utf8_lossy(&line)));
            self.lines.push_back(value);
        }
    }

    /// The next whole line that came, read without waiting.
    fn next(&mut self) -> Option<Value> {
        if self.lines.is_empty() {
            self.read();
        }
        self.lines.pop_front()
    }
}

/// What the reads gave.
#[derive(Debug)]
struct Reads {
    outputs: Vec<Value>,
    workspaces: Vec<Value>,
    focused: Option<u64>,
    windows: Vec<Value>,
}

/// A window's facts the events tell, as the oracle compares them: neither where it is drawn now
/// nor when its motion ends, which the reads alone give, nor its seat, the socket's, nor whether
/// it is focused, which the focus gives.
fn facts(window: &Value) -> Value {
    let mut facts = serde_json::Map::new();
    for key in [
        "id",
        "app_id",
        "title",
        "pid",
        "shell",
        "output",
        "workspace_id",
        "workspace",
        "place",
        "floating",
        "fullscreen",
        "minimised",
        "unresponsive",
    ] {
        facts.insert(key.to_owned(), window[key].clone());
    }
    Value::Object(facts)
}

/// A workspace's facts the events tell, as the oracle compares them: its id, name, output and
/// whether it is shown; the windows it holds are compared from the windows' own `workspace_id`.
fn workspace_facts(id: &Value, name: &Value, output: &Value, shown: &Value) -> Value {
    json!({ "id": id, "name": name, "output": output, "shown": shown })
}

/// Each workspace of `outputs`, a list of `workspaces`' outputs, with its facts, by id.
fn workspaces_by_id(outputs: &[Value]) -> Result<BTreeMap<u64, Value>, String> {
    let mut workspaces = BTreeMap::new();
    for output in outputs {
        for workspace in output["workspaces"].as_array().ok_or("no workspaces")? {
            let id = workspace["id"].as_u64().ok_or("no id")?;
            let facts = workspace_facts(
                &workspace["id"],
                &workspace["name"],
                &output["output"],
                &workspace["shown"],
            );
            if workspaces.insert(id, facts).is_some() {
                return Err(format!("workspace {id} listed twice"));
            }
        }
    }
    Ok(workspaces)
}

/// What a subscriber read, folded (ADR-0182's oracle on the wire): its state, its pages, and the
/// events after them. A window told opened is tiled, not fullscreen, not minimised and answering,
/// and rests nowhere, until an event says otherwise.
#[derive(Debug, Default)]
struct Fold {
    /// Whether `synced` came after its last state.
    synced: bool,
    /// The log's position of its last state, then of its last event.
    seq: u64,
    outputs: BTreeMap<u64, Value>,
    /// Each workspace's facts ([`workspace_facts`]), by id.
    workspaces: BTreeMap<u64, Value>,
    focused: Option<u64>,
    windows: BTreeMap<u64, Value>,
    /// The windows its states and pages held, never to be told opened.
    stated: BTreeSet<u64>,
    /// The events read, as they came.
    events: Vec<Value>,
    /// How many `missed` it read, and their counts.
    missed: Vec<u64>,
}

impl Fold {
    fn apply_all(&mut self, messages: &[Value]) -> Result<(), String> {
        for message in messages {
            self.apply(message)
                .map_err(|error| format!("{message}: {error}"))?;
        }
        Ok(())
    }

    /// The window `message` names, told opened before.
    fn window(&mut self, message: &Value) -> Result<&mut Value, String> {
        let id = message["window"].as_u64().ok_or("no window")?;
        self.windows
            .get_mut(&id)
            .ok_or_else(|| format!("window {id} was never told"))
    }

    fn apply(&mut self, message: &Value) -> Result<(), String> {
        let kind = message["kind"].as_str().ok_or("no kind")?;
        match kind {
            "state" => {
                self.synced = false;
                self.seq = message["seq"].as_u64().ok_or("no seq")?;
                self.outputs = message["outputs"]
                    .as_array()
                    .ok_or("no outputs")?
                    .iter()
                    .map(|output| (output["id"].as_u64().unwrap_or(0), output.clone()))
                    .collect();
                self.workspaces =
                    workspaces_by_id(message["workspaces"].as_array().ok_or("no workspaces")?)?;
                self.focused = message["focused"].as_u64();
                self.windows.clear();
                self.add_windows(message)?;
                return Ok(());
            }
            "windows" => {
                if self.synced {
                    return Err("a page after synced".to_owned());
                }
                return self.add_windows(message);
            }
            "synced" => {
                self.synced = true;
                return Ok(());
            }
            "missed" => {
                self.missed
                    .push(message["count"].as_u64().ok_or("no count")?);
                self.synced = false;
                return Ok(());
            }
            _ => {}
        }
        if !self.synced {
            return Err("an event before synced".to_owned());
        }
        let seq = message["seq"].as_u64().ok_or("no seq")?;
        if seq <= self.seq {
            return Err(format!("seq {seq} after {}", self.seq));
        }
        self.seq = seq;
        self.events.push(message.clone());
        let id = message["window"].as_u64();
        match kind {
            "window_opened" => {
                let id = id.ok_or("no window")?;
                if self.stated.contains(&id) || self.windows.contains_key(&id) {
                    return Err(format!("window {id} of the state told opened"));
                }
                let mut opened = json!({
                    "id": id, "output": null, "workspace_id": null, "workspace": null,
                    "place": null, "floating": false, "fullscreen": false, "minimised": false,
                    "unresponsive": false,
                });
                for key in ["app_id", "title", "pid", "shell"] {
                    opened[key] = message[key].clone();
                }
                self.windows.insert(id, opened);
            }
            "window_closed" => {
                let id = id.ok_or("no window")?;
                self.windows
                    .remove(&id)
                    .ok_or_else(|| format!("window {id} closed, never told"))?;
            }
            "window_changed" => self.set(message, &["title", "app_id"])?,
            "window_placed" => {
                self.set(message, &["output", "workspace_id", "workspace", "place"])?;
            }
            "window_state_changed" => {
                self.set(message, &["floating", "fullscreen", "minimised"])?;
            }
            "window_unresponsive" => self.window(message)?["unresponsive"] = json!(true),
            "window_responsive" => self.window(message)?["unresponsive"] = json!(false),
            "focus" => self.focused = id,
            "output_added" => {
                let output = message["output"].as_u64().ok_or("no output")?;
                if self
                    .outputs
                    .insert(output, message["description"].clone())
                    .is_some()
                {
                    return Err(format!("output {output} added twice"));
                }
            }
            "output_changed" => {
                let output = message["output"].as_u64().ok_or("no output")?;
                let described = self
                    .outputs
                    .get_mut(&output)
                    .ok_or_else(|| format!("output {output} never told"))?;
                *described = message["description"].clone();
            }
            "output_removed" => {
                let output = message["output"].as_u64().ok_or("no output")?;
                self.outputs
                    .remove(&output)
                    .ok_or_else(|| format!("output {output} removed, never told"))?;
            }
            "workspace_added" | "workspace_changed" => {
                let id = message["workspace_id"].as_u64().ok_or("no workspace_id")?;
                if !self
                    .outputs
                    .contains_key(&message["output"].as_u64().unwrap_or(0))
                {
                    return Err(format!("workspace {id} on an output never told"));
                }
                let facts = workspace_facts(
                    &message["workspace_id"],
                    &message["name"],
                    &message["output"],
                    &message["shown"],
                );
                let before = self.workspaces.insert(id, facts);
                match (kind, before) {
                    ("workspace_added", Some(_)) => {
                        return Err(format!("workspace {id} added twice"));
                    }
                    ("workspace_changed", None) => {
                        return Err(format!("workspace {id} changed, never told"));
                    }
                    _ => {}
                }
            }
            "workspace_removed" => {
                let id = message["workspace_id"].as_u64().ok_or("no workspace_id")?;
                self.workspaces
                    .remove(&id)
                    .ok_or_else(|| format!("workspace {id} removed, never told"))?;
            }
            "client_left" | "client_refused" => {}
            other => return Err(format!("a kind the oracle does not know: {other}")),
        }
        Ok(())
    }

    /// Adds the windows of a state or a page.
    fn add_windows(&mut self, message: &Value) -> Result<(), String> {
        for window in message["windows"].as_array().ok_or("no windows")? {
            let id = window["id"].as_u64().ok_or("no id")?;
            if self.windows.insert(id, facts(window)).is_some() {
                return Err(format!("window {id} given twice"));
            }
            self.stated.insert(id);
        }
        Ok(())
    }

    /// Sets `keys` of the window `message` names from it.
    fn set(&mut self, message: &Value, keys: &[&str]) -> Result<(), String> {
        let window = self.window(message)?;
        for key in keys {
            window[*key] = message[*key].clone();
        }
        Ok(())
    }

    /// Compares what it folded with `reads`: every output, the focus, every window's facts, and
    /// the whole of `workspaces`: each workspace's id, name, output and whether it is shown, and
    /// the windows it holds, which the folded windows' `workspace_id` give. The order of an
    /// output's workspaces, and of a workspace's windows, is the reads' alone: the lists are
    /// compared in no order.
    fn compare(&self, reads: &Reads) -> Result<(), String> {
        if !self.synced {
            return Err("not synced".to_owned());
        }
        let outputs: BTreeMap<u64, Value> = reads
            .outputs
            .iter()
            .map(|output| (output["id"].as_u64().unwrap_or(0), output.clone()))
            .collect();
        if outputs != self.outputs {
            return Err(format!(
                "outputs read {outputs:?}, folded {:?}",
                self.outputs
            ));
        }
        if reads.focused != self.focused {
            return Err(format!(
                "focus read {:?}, folded {:?}",
                reads.focused, self.focused
            ));
        }
        let windows: BTreeMap<u64, Value> = reads
            .windows
            .iter()
            .map(|window| (window["id"].as_u64().unwrap_or(0), facts(window)))
            .collect();
        if windows != self.windows {
            return Err(format!(
                "windows read {windows:#?}, folded {:#?}",
                self.windows
            ));
        }
        let workspaces = workspaces_by_id(&reads.workspaces)?;
        if workspaces != self.workspaces {
            return Err(format!(
                "workspaces read {workspaces:#?}, folded {:#?}",
                self.workspaces
            ));
        }
        for output in &reads.workspaces {
            for workspace in output["workspaces"].as_array().into_iter().flatten() {
                let read: BTreeSet<u64> = workspace["windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_u64)
                    .collect();
                let folded: BTreeSet<u64> = self
                    .windows
                    .iter()
                    .filter(|(_, window)| window["workspace_id"] == workspace["id"])
                    .map(|(&id, _)| id)
                    .collect();
                if read != folded {
                    return Err(format!(
                        "workspace {} holds {read:?}, folded {folded:?}",
                        workspace["id"]
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A subscriber on a bench, and what it folded.
struct Subscriber {
    wire: Wire,
    fold: Fold,
}

impl Subscriber {
    /// Subscribes on `bench`, to every kind, and reads its state to `synced`: sent once no
    /// arrangement is pending.
    fn new(bench: &mut Bench) -> Subscriber {
        let mut wire = bench.connect();
        wire.send(r#"{"kind":"subscribe"}"#);
        bench.settle();
        let mut subscriber = Subscriber {
            wire,
            fold: Fold::default(),
        };
        subscriber.read(bench);
        assert!(subscriber.fold.synced, "the state, then synced");
        subscriber
    }

    /// Reads what it was sent, and folds it in.
    fn read(&mut self, bench: &mut Bench) -> Vec<Value> {
        let read = bench.drain(&mut self.wire);
        if let Err(error) = self.fold.apply_all(&read) {
            panic!("{error}");
        }
        read
    }
}

/// One step of a written sequence or a random one.
#[derive(Debug, Clone)]
enum Step {
    /// A window opens, with an application id and a title of this number.
    Open(u8),
    /// The window at this index, among those the story opened, modulo their count: closed.
    Close(usize),
    /// Its title set.
    Title(usize, u8),
    /// A command through the socket, its window or output named by index.
    Command(Order),
    /// A window opens and closes within one round.
    OpenAndClose,
}

/// A command, its window and output picked by index among those open, modulo their count.
#[derive(Debug, Clone)]
enum Order {
    Floating(usize, bool),
    Fullscreen(usize, bool),
    Minimise(usize),
    Focus(usize),
    AddWorkspace(u8),
    /// The workspace of this number shown, made if it is not there.
    FocusWorkspace(u8),
    /// The workspace of this number named no more.
    RemoveWorkspace(u8),
    MoveToWorkspace(usize, u8),
    AddOutput,
    ConfigureOutput(usize, u16),
    RemoveOutput(usize),
    MoveToOutput(usize, usize),
}

/// A run of steps on a bench, its subscribers folding what they read.
struct Run {
    bench: Bench,
    client: Client,
    reader: Wire,
    /// The windows open, by their index in the client, with their ids.
    open: Vec<(usize, u64)>,
    subscribers: Vec<Subscriber>,
}

impl Run {
    fn new(name: &str) -> Run {
        let mut bench = Bench::new(name);
        let client = Client::connect_to(&mut bench.compositor, bench.seat);
        let reader = bench.connect();
        let subscribers = vec![Subscriber::new(&mut bench)];
        Run {
            bench,
            client,
            reader,
            open: Vec::new(),
            subscribers,
        }
    }

    /// The id of the window the story opened at `index`, modulo their count.
    fn window(&self, index: usize) -> Option<u64> {
        (!self.open.is_empty()).then(|| self.open[index % self.open.len()].1)
    }

    /// The outputs' ids, as the reads give them.
    fn outputs(&mut self) -> Vec<u64> {
        let read = self
            .bench
            .ask(&mut self.reader, "outputs", &json!({ "kind": "outputs" }));
        read["ok"]["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|output| output["id"].as_u64())
            .collect()
    }

    /// The command `order` names, if what it names is there.
    fn request(&mut self, order: &Order) -> Option<Value> {
        let outputs = self.outputs();
        let output = |index: usize| outputs.get(index % outputs.len().max(1)).copied();
        Some(match *order {
            Order::Floating(window, on) => {
                json!({ "kind": "set_floating", "window": self.window(window)?, "on": on })
            }
            Order::Fullscreen(window, on) => {
                json!({ "kind": "set_fullscreen", "window": self.window(window)?, "on": on })
            }
            Order::Minimise(window) => {
                json!({ "kind": "minimise", "window": self.window(window)? })
            }
            Order::Focus(window) => {
                json!({ "kind": "focus_window", "window": self.window(window)? })
            }
            Order::AddWorkspace(name) => {
                json!({ "kind": "add_workspace", "name": format!("w{name}") })
            }
            Order::FocusWorkspace(name) => {
                json!({ "kind": "focus_workspace", "name": format!("w{name}") })
            }
            Order::RemoveWorkspace(name) => {
                json!({ "kind": "remove_workspace", "name": format!("w{name}") })
            }
            Order::MoveToWorkspace(window, name) => json!({
                "kind": "move_window_to_workspace", "window": self.window(window)?,
                "workspace": format!("w{name}"),
            }),
            Order::AddOutput => json!({ "kind": "add_output", "width": 640, "height": 360,
                                       "rate": 60.0, "scale": 1.0 }),
            Order::ConfigureOutput(index, rate) => json!({
                "kind": "configure_output", "output": output(index)?, "rate": f64::from(rate),
            }),
            Order::RemoveOutput(index) => {
                json!({ "kind": "remove_output", "output": output(index)? })
            }
            Order::MoveToOutput(window, index) => json!({
                "kind": "move_window_to_output", "window": self.window(window)?,
                "output": output(index)?,
            }),
        })
    }

    /// The id of the window the client opened last.
    fn last_window_id(&mut self, before: &BTreeSet<u64>) -> u64 {
        let windows = self.bench.windows(&mut self.reader);
        let ids: BTreeSet<u64> = windows
            .iter()
            .filter_map(|window| window["id"].as_u64())
            .collect();
        let new: Vec<u64> = ids.difference(before).copied().collect();
        assert_eq!(new.len(), 1, "one window opened: {new:?}");
        new[0]
    }

    /// Does `step`; a command Yuna refuses changes nothing, and is allowed when `may_refuse`.
    fn apply(&mut self, step: &Step, may_refuse: bool) {
        match step {
            Step::Open(number) => {
                let before: BTreeSet<u64> = self.open.iter().map(|(_, id)| *id).collect();
                let window = self.bench.open(
                    &mut self.client,
                    &format!("org.example.w{number}"),
                    &format!("title {number}"),
                );
                self.bench.settle();
                let id = self.last_window_id(&before);
                self.open.push((window, id));
            }
            Step::Close(index) => {
                if self.open.is_empty() {
                    return;
                }
                let (window, _) = self.open.remove(index % self.open.len());
                self.client.close(window);
                self.client.roundtrip(&mut self.bench.compositor);
            }
            Step::Title(index, number) => {
                if self.open.is_empty() {
                    return;
                }
                let (window, _) = self.open[index % self.open.len()];
                self.client.set_title(window, &format!("renamed {number}"));
                self.client.roundtrip(&mut self.bench.compositor);
            }
            Step::OpenAndClose => {
                let window = self.client.create_window();
                self.client.commit(window);
                self.client.roundtrip(&mut self.bench.compositor);
                self.client.ack(window);
                self.client.attach(window, 64, 48, RED);
                self.client.commit(window);
                self.client.close(window);
                self.client.roundtrip(&mut self.bench.compositor);
            }
            Step::Command(order) => {
                let Some(request) = self.request(order) else {
                    return;
                };
                let kind = request["kind"].as_str().unwrap_or("command").to_owned();
                let reply_kind = match kind.as_str() {
                    "add_output" | "configure_output" => kind.as_str(),
                    _ => "command",
                };
                let reply = self.bench.ask(&mut self.reader, reply_kind, &request);
                assert!(
                    may_refuse || reply["ok"].is_object(),
                    "{request} refused: {reply}"
                );
            }
        }
    }

    /// Settles, then checks that each subscriber's fold equals the reads.
    fn check(&mut self, step: &Step) {
        self.bench.settle();
        for subscriber in &mut self.subscribers {
            subscriber.read(&mut self.bench);
        }
        let reads = self.bench.reads(&mut self.reader);
        for (index, subscriber) in self.subscribers.iter().enumerate() {
            if let Err(error) = subscriber.fold.compare(&reads) {
                panic!("after {step:?}, subscriber {index}: {error}");
            }
        }
    }

    fn steps(&mut self, steps: &[Step], may_refuse: bool) {
        for step in steps {
            self.apply(step, may_refuse);
            self.check(step);
        }
    }
}

/// The oracle on the wire, a written sequence: what each subscriber reads, folded, equals what
/// `outputs`, `workspaces`, `focused` and `windows` read on another connection, after each of:
/// windows opened, retitled, floated, made fullscreen and back, minimised and restored, moved to
/// a workspace and to another output, closed, and opened and closed within one round; an output
/// added, configured and removed, its windows and workspaces moved back; a workspace added,
/// shown, named no more, and gone once hidden empty. A second subscriber, joining once windows
/// exist, is never told them opened, and folds alike.
#[test]
fn a_subscription_folds_into_the_reads() {
    let mut run = Run::new("written");
    run.steps(&[Step::Open(1), Step::Open(2)], false);
    let joining = Subscriber::new(&mut run.bench);
    assert_eq!(
        joining.fold.windows.len(),
        2,
        "its state holds both windows"
    );
    run.subscribers.push(joining);
    run.steps(
        &[
            Step::Title(0, 1),
            Step::Command(Order::Floating(0, true)),
            Step::Command(Order::Fullscreen(1, true)),
            Step::Command(Order::Fullscreen(1, false)),
            Step::Command(Order::Minimise(0)),
            Step::Command(Order::Focus(0)),
            Step::Command(Order::AddOutput),
            Step::Command(Order::MoveToOutput(1, 1)),
            Step::Command(Order::AddWorkspace(2)),
            Step::Command(Order::MoveToWorkspace(0, 2)),
            Step::Command(Order::ConfigureOutput(1, 30)),
            Step::Command(Order::RemoveOutput(1)),
            Step::Command(Order::FocusWorkspace(3)),
            Step::Command(Order::RemoveWorkspace(3)),
            Step::Command(Order::FocusWorkspace(2)),
            Step::Open(3),
            Step::Close(0),
            Step::OpenAndClose,
        ],
        false,
    );
    let kinds_told = |fold: &Fold| -> BTreeSet<String> {
        fold.events
            .iter()
            .filter_map(|event| event["kind"].as_str().map(str::to_owned))
            .collect()
    };
    let told = kinds_told(&run.subscribers[0].fold);
    for kind in [
        "window_opened",
        "window_closed",
        "window_changed",
        "window_placed",
        "window_state_changed",
        "focus",
        "output_added",
        "output_changed",
        "output_removed",
        "workspace_added",
        "workspace_changed",
        "workspace_removed",
    ] {
        assert!(told.contains(kind), "{kind} never told: {told:?}");
    }
    let opened_by_the_second: Vec<u64> = run.subscribers[1]
        .fold
        .events
        .iter()
        .filter(|event| event["kind"] == "window_opened")
        .filter_map(|event| event["window"].as_u64())
        .collect();
    let stated: Vec<u64> = run.subscribers[1].fold.stated.iter().copied().collect();
    assert!(
        opened_by_the_second.iter().all(|id| !stated.contains(id)),
        "a window of the state told opened: {opened_by_the_second:?}, state {stated:?}"
    );
}

fn order() -> impl Strategy<Value = Order> {
    let window = 0_usize..4;
    let output = 0_usize..3;
    prop_oneof![
        (window.clone(), any::<bool>()).prop_map(|(window, on)| Order::Floating(window, on)),
        (window.clone(), any::<bool>()).prop_map(|(window, on)| Order::Fullscreen(window, on)),
        window.clone().prop_map(Order::Minimise),
        window.clone().prop_map(Order::Focus),
        (0_u8..2).prop_map(Order::AddWorkspace),
        (0_u8..2).prop_map(Order::FocusWorkspace),
        (0_u8..2).prop_map(Order::RemoveWorkspace),
        (window.clone(), 0_u8..2).prop_map(|(window, name)| Order::MoveToWorkspace(window, name)),
        Just(Order::AddOutput),
        (output.clone(), prop::sample::select(vec![30_u16, 60, 75]))
            .prop_map(|(output, rate)| Order::ConfigureOutput(output, rate)),
        output.clone().prop_map(Order::RemoveOutput),
        (window, output).prop_map(|(window, output)| Order::MoveToOutput(window, output)),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (0_u8..8).prop_map(Step::Open),
        1 => (0_usize..4).prop_map(Step::Close),
        2 => (0_usize..4, 0_u8..4).prop_map(|(window, title)| Step::Title(window, title)),
        4 => order().prop_map(Step::Command),
        1 => Just(Step::OpenAndClose),
    ]
}

/// The oracle on the wire over random steps: the written sequence's kinds of step in any order,
/// what Yuna refuses allowed, and a second subscriber joining halfway. 16 cases of up to 16
/// steps; `PROPTEST_CASES=<n>` runs `n`. A failure shrinks to the shortest sequence that still
/// fails, printed as its steps.
#[test]
fn random_steps_fold_into_the_reads() {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(16);
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let strategy = prop::collection::vec(step(), 1..16);
    let outcome = runner.run(&strategy, |steps| {
        let mut run = Run::new("random");
        let half = steps.len() / 2;
        run.steps(&steps[..half], true);
        let joining = Subscriber::new(&mut run.bench);
        run.subscribers.push(joining);
        run.steps(&steps[half..], true);
        Ok(())
    });
    if let Err(error) = outcome {
        panic!("{error}");
    }
}

/// A subscriber that never reads while more than the log's 1,024 events pass is never closed,
/// and Yuna stays at rest meanwhile, nothing waking it for that subscriber. Once it reads, it gets
/// the events its socket held, then `missed` with the exact count, the events after its last
/// one that the log dropped, then the state again, at the log's newest event, then `synced`.
#[test]
fn a_subscriber_that_never_reads_is_told_what_it_missed() {
    let mut bench = Bench::new("never-reads");
    let mut client = Client::connect_to(&mut bench.compositor, bench.seat);
    let window = bench.open(&mut client, "org.example.Busy", "0");
    bench.settle();
    let mut subscriber = Subscriber::new(&mut bench);
    // A title of 500 bytes makes each event some 600 bytes: a socket's buffer, a few hundred
    // KiB, fills within the first thousand.
    let long = "t".repeat(500);
    let changes = 3_000;
    for change in 0..changes {
        client.set_title(window, &format!("{change} {long}"));
        client.roundtrip(&mut bench.compositor);
        bench.server.serve(&mut bench.compositor);
    }
    let before = bench.compositor.rest_counts();
    for _ in 0..8 {
        bench.round();
    }
    let idle = bench.compositor.rest_counts().since(&before);
    assert_eq!(
        idle.woke, 0,
        "a subscriber that does not read wakes nothing: {idle:?}"
    );

    let read = bench.drain(&mut subscriber.wire);
    let missed_at = read
        .iter()
        .position(|message| message["kind"] == "missed")
        .expect("missed is told");
    let last_before = read[..missed_at]
        .iter()
        .rev()
        .find_map(|message| message["seq"].as_u64())
        .expect("events came before missed");
    let count = read[missed_at]["count"].as_u64().expect("its count");
    let state = &read[missed_at + 1];
    assert_eq!(state["kind"], "state", "the state follows missed");
    let newest = state["seq"].as_u64().expect("its seq");
    assert_eq!(
        count,
        newest - yuna::ipc::MAX_EVENTS as u64 - last_before,
        "missed is exact: the log keeps its newest {} events",
        yuna::ipc::MAX_EVENTS
    );
    assert!(count > 0);
    assert!(
        newest >= changes,
        "each change was logged: {newest} of {changes}"
    );
    assert_eq!(
        read.last().map(|message| &message["kind"]),
        Some(&json!("synced"))
    );
    assert!(!subscriber.wire.closed, "never closed for being slow");
    if let Err(error) = subscriber.fold.apply_all(&read) {
        panic!("{error}");
    }
    assert_eq!(subscriber.fold.missed, vec![count]);
    let mut reader = bench.connect();
    let reads = bench.reads(&mut reader);
    if let Err(error) = subscriber.fold.compare(&reads) {
        panic!("{error}");
    }
}

/// The state of 10,000 windows, Yuna's bound, ten clients of 1,000: it comes in pages of 1,024
/// at most, one a round, the state's first; each page describes its own windows alone, as the
/// compositor counts them (`Counters::windows_described_for_pages`); every window is given once,
/// in id order, then `synced`. No time is read.
#[test]
fn the_state_of_10000_windows_comes_in_pages_each_describing_its_own() {
    let mut bench = Bench::new("10000");
    let clients = MAX_WINDOWS / MAX_WINDOWS_PER_CLIENT;
    let kept: Vec<(Client, Vec<usize>)> = (0..clients)
        .map(|client| bench.open_many(MAX_WINDOWS_PER_CLIENT, &format!("{client}-")))
        .collect();
    bench.settle();
    assert_eq!(bench.compositor.windows().len(), MAX_WINDOWS);

    let mut wire = bench.connect();
    wire.send(r#"{"kind":"subscribe"}"#);
    let mut ids = Vec::new();
    // The windows each round described, for the rounds that described some, and each page's,
    // in the order they came: a page larger than the socket's buffer comes over later rounds.
    let mut described_by_round = Vec::new();
    let mut pages = Vec::new();
    let mut synced = false;
    for _ in 0..1_000 {
        let before = bench.compositor.counters().windows_described_for_pages;
        bench.round();
        let described = bench.compositor.counters().windows_described_for_pages - before;
        if described > 0 {
            described_by_round.push(described);
        }
        while let Some(message) = wire.next() {
            assert_message_held(&message);
            if message["kind"] == "state" || message["kind"] == "windows" {
                let page: Vec<u64> = message["windows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|window| window["id"].as_u64())
                    .collect();
                pages.push(page.len() as u64);
                ids.extend(page);
            }
            synced |= message["kind"] == "synced";
        }
        if synced {
            break;
        }
    }
    eprintln!(
        "the state of {} windows came in pages of {pages:?}",
        ids.len()
    );
    assert!(synced, "synced came");
    assert_eq!(ids.len(), MAX_WINDOWS);
    assert!(
        ids.windows(2).all(|pair| pair[0] < pair[1]),
        "in id order, once each"
    );
    assert!(
        pages
            .iter()
            .all(|&page| page <= yuna::ipc::MAX_WINDOWS_PER_PAGE as u64)
    );
    assert_eq!(
        pages.len(),
        MAX_WINDOWS.div_ceil(yuna::ipc::MAX_WINDOWS_PER_PAGE)
    );
    assert_eq!(
        described_by_round, pages,
        "each round that read windows described one page's alone"
    );
    drop(kept);
}

/// The rule that a page's events are not sent, where it matters: 1,100 windows, the state holding
/// the first 1,024 and a second page the rest ([`ManyWindows`]). Between the state's read and the
/// second page's, a window of the second page's range is retitled, one closes and one opens on
/// the workspace shown; a window of the state's is retitled. The second page holds the new title
/// and the new window and not the closed one, and no event tells any of the three: a window of a
/// page is never told opened. The state's window's new title is told. What the subscriber folds
/// equals the reads, with nothing missed.
#[test]
fn a_window_changed_between_two_pages_is_told_by_one_of_them() {
    let mut bench = Bench::new("between-pages");
    let mut reader = bench.connect();
    let ManyWindows {
        first: (mut first, first_windows),
        second: (mut second, second_windows),
        ids,
        state_last,
    } = ManyWindows::open(&mut bench, &mut reader);
    let (in_state, renamed, closed) = (ids["a10"], ids["b60"], ids["b70"]);
    assert!(in_state <= state_last && renamed > state_last && closed > state_last);

    let mut wire = bench.connect();
    wire.send(r#"{"kind":"subscribe"}"#);
    bench.until_state_sent(&mut wire);
    // The clients' requests, which the compositor handles without the socket served: the next
    // round logs them, then reads the second page, once arranged.
    second.set_title(second_windows[60], "renamed in the second page");
    second.close(second_windows[70]);
    first.set_title(first_windows[10], "renamed after the state");
    second.roundtrip(&mut bench.compositor);
    first.roundtrip(&mut bench.compositor);
    bench.open(&mut second, "org.example.Opened", "opened between");
    bench.settle();
    let read = bench.drain(&mut wire);

    let state = &read[0];
    assert_eq!(state["kind"], "state");
    let in_state_described = state["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|window| window["id"] == in_state)
        .expect("the state holds its window");
    assert_eq!(
        in_state_described["title"], "a10",
        "the state was read before the change"
    );
    let pages: Vec<&Value> = read
        .iter()
        .filter(|message| message["kind"] == "windows")
        .collect();
    assert_eq!(pages.len(), 1, "one page after the state");
    let page: BTreeMap<u64, &Value> = pages[0]["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|window| (window["id"].as_u64().expect("an id"), window))
        .collect();
    assert_eq!(page[&renamed]["title"], "renamed in the second page");
    assert!(
        !page.contains_key(&closed),
        "the page was read after the close"
    );
    let opened = page
        .values()
        .find(|window| window["title"] == "opened between")
        .and_then(|window| window["id"].as_u64())
        .expect("the page holds the window opened");
    let synced = read
        .iter()
        .position(|message| message["kind"] == "synced")
        .expect("synced");
    let events = &read[synced + 1..];
    let windows_told: BTreeSet<u64> = events
        .iter()
        .filter(|event| {
            event["kind"]
                .as_str()
                .is_some_and(|kind| kind.starts_with("window_"))
        })
        .filter_map(|event| event["window"].as_u64())
        .collect();
    for (window, what) in [
        (renamed, "retitled"),
        (closed, "closed"),
        (opened, "opened"),
    ] {
        assert!(
            !windows_told.contains(&window),
            "window {window}, {what} before the page that listed it, is told again: {events:?}"
        );
    }
    assert!(
        events.iter().any(|event| event["kind"] == "window_changed"
            && event["window"] == in_state
            && event["title"] == "renamed after the state"),
        "the state's window's change is told: {events:?}"
    );

    let mut fold = Fold::default();
    if let Err(error) = fold.apply_all(&read) {
        panic!("{error}");
    }
    assert!(fold.missed.is_empty(), "nothing missed: {:?}", fold.missed);
    let reads = bench.reads(&mut reader);
    if let Err(error) = fold.compare(&reads) {
        panic!("{error}");
    }
}

/// A page waits for no arrangement to be pending, as the state does. A window of the second page
/// is moved to another workspace, then back, and the workspace shown before is shown again, all
/// before the arrangement: the arrangement finds every window where it was told, and tells
/// nothing, so that a page read in between would keep the workspace the window left. The
/// commands are served while the manual clock stands, so that the arrangement stays pending
/// while the state drains whole; no page comes until the clock moves and all is back.
#[test]
fn a_page_waits_for_the_arrangement_pending() {
    let mut bench = Bench::new("page-waits");
    let mut reader = bench.connect();
    let many = ManyWindows::open(&mut bench, &mut reader);
    bench.command(
        &mut reader,
        &json!({ "kind": "add_workspace", "name": "away" }),
    );
    bench.settle();
    let moved = many.ids["b60"];
    assert!(moved > many.state_last);

    let mut wire = bench.connect();
    wire.send(r#"{"kind":"subscribe"}"#);
    bench.until_state_sent(&mut wire);
    let move_to = |workspace: &str| json!({ "kind": "move_window_to_workspace", "window": moved, "workspace": workspace });
    bench.command(&mut reader, &move_to("away"));
    let while_pending = bench.drain(&mut wire);
    assert!(bench.compositor.arrangement_pending());
    // A move focuses the window it names first, which shows its workspace.
    bench.command(&mut reader, &move_to("home"));
    bench.command(
        &mut reader,
        &json!({ "kind": "focus_workspace", "name": "shown" }),
    );
    bench.settle();
    let after = bench.drain(&mut wire);

    // What matters first: what the subscriber folds is what the reads give.
    let mut fold = Fold::default();
    for messages in [&while_pending, &after] {
        if let Err(error) = fold.apply_all(messages) {
            panic!("{error}");
        }
    }
    let reads = bench.reads(&mut reader);
    if let Err(error) = fold.compare(&reads) {
        panic!("{error}");
    }
    // Then why: the state came whole while the arrangement was pending, and the page waited.
    assert_eq!(
        while_pending.first().map(|message| &message["kind"]),
        Some(&json!("state")),
        "the state came whole"
    );
    assert!(
        while_pending
            .iter()
            .all(|message| message["kind"] != "windows"),
        "no page while an arrangement is pending"
    );
    let page = after
        .iter()
        .find(|message| message["kind"] == "windows")
        .expect("the page, once arranged");
    let described = page["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|window| window["id"] == moved)
        .expect("the page holds the window moved");
    assert_eq!(described["workspace"], "home");
    drop(many);
}

/// A subscriber is one-way: a request it sends after `subscribe` gets no answer, and its stream
/// goes on, a window opening told. Having sent more, it is no longer watched for its peer gone:
/// once it leaves, the next write to it fails and closes it. A subscriber that sent nothing more
/// is closed as soon as its peer hangs up, no write needed. Once the last has left, the compositor
/// builds no event: a title changed reads no window for them
/// (`Compositor::windows_described_for_events`, which counts since watching began).
#[test]
fn a_subscriber_answers_nothing_more_and_its_leaving_stops_the_events() {
    let mut bench = Bench::new("one-way");
    let mut client = Client::connect_to(&mut bench.compositor, bench.seat);
    let mut talkative = Subscriber::new(&mut bench);
    talkative.wire.send(r#"{"kind":"version"}"#);
    let window = bench.open(&mut client, "org.example.After", "after");
    bench.settle();
    let read = talkative.read(&mut bench);
    assert!(
        read.iter().all(|message| message.get("ok").is_none()),
        "a request after subscribe is not answered: {read:?}"
    );
    assert!(
        read.iter().any(|message| message["kind"] == "window_opened"
            && message["app_id"] == "org.example.After"),
        "the stream goes on: {read:?}"
    );
    drop(talkative);
    bench.settle();
    assert!(
        bench.compositor.windows_described_for_events() > 0,
        "still watched: its peer gone is found at the next write"
    );
    client.set_title(window, "written to a peer gone");
    client.roundtrip(&mut bench.compositor);
    bench.settle();
    assert_eq!(
        bench.compositor.windows_described_for_events(),
        0,
        "the write failed, the last subscriber is closed, the events unwatched"
    );
    client.set_title(window, "unwatched");
    client.roundtrip(&mut bench.compositor);
    bench.settle();
    assert_eq!(
        bench.compositor.windows_described_for_events(),
        0,
        "no event is built once the last subscriber left"
    );

    let mut quiet = Subscriber::new(&mut bench);
    assert_eq!(
        quiet.fold.windows.len(),
        1,
        "a new subscriber's state holds the window"
    );
    client.set_title(window, "watched again");
    client.roundtrip(&mut bench.compositor);
    bench.settle();
    let read = quiet.read(&mut bench);
    assert!(
        read.iter()
            .any(|message| message["kind"] == "window_changed"
                && message["title"] == "watched again"),
        "{read:?}"
    );
    assert!(bench.compositor.windows_described_for_events() > 0);
    drop(quiet);
    bench.settle();
    assert_eq!(
        bench.compositor.windows_described_for_events(),
        0,
        "a subscriber that hung up is closed at once, no write needed"
    );
}

/// A subscriber that leaves while another copy of its socket's descriptor exists, as in a process
/// another test forked and has not yet run its program in, is closed at once all the same: its
/// [`Wire`] shuts the connection down rather than only closing it.
#[test]
fn a_subscriber_leaving_while_a_copy_of_its_socket_lives_is_closed_at_once() {
    let mut bench = Bench::new("left-with-a-copy");
    let mut client = Client::connect(&mut bench.compositor);
    let window = bench.open(&mut client, "org.example.Copy", "copy");
    let subscriber = Subscriber::new(&mut bench);
    let copy = subscriber.wire.stream.try_clone().expect("a copy");
    drop(subscriber);
    bench.settle();
    client.set_title(window, "unwatched");
    client.roundtrip(&mut bench.compositor);
    bench.settle();
    assert_eq!(bench.compositor.windows_described_for_events(), 0);
    drop(copy);
}

/// A subscription to a kind Yuna does not know, to none, or to MCP's own `program_exited` is
/// refused as a value out of its range, `invalid_value`, and its connection stays two-way:
/// served on, not subscribed.
#[test]
fn a_subscription_to_kinds_it_cannot_tell_is_refused() {
    let mut bench = Bench::new("refused-kinds");
    let mut wire = bench.connect();
    for kinds in [
        json!(["window_frobnicated"]),
        json!([]),
        json!(["window_opened", "program_exited"]),
    ] {
        let refused = bench.ask(
            &mut wire,
            "error",
            &json!({ "kind": "subscribe", "kinds": kinds }),
        );
        assert_eq!(refused["error"]["reason"], "invalid_value", "{refused}");
    }
    let version = bench.ask(&mut wire, "version", &json!({ "kind": "version" }));
    assert!(version["ok"].is_object(), "served on: {version}");
}

/// What a `yuna msg` child prints, line by line, read on a thread of its own.
fn lines_of(stdout: ChildStdout) -> mpsc::Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    receiver
}

/// The next line from `lines`, as JSON matching the contract, within [`PATIENCE`].
fn next_message(lines: &mpsc::Receiver<String>, yuna: &Yuna) -> Value {
    let line = lines.recv_timeout(PATIENCE).unwrap_or_else(|_| {
        panic!(
            "yuna msg printed nothing more\n{}",
            yuna_run::log_tail(&yuna.log)
        )
    });
    let message: Value =
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line:?}"));
    assert_message_held(&message);
    message
}

/// Opens a window of the story's own process on `yuna`'s seat, with `app_id`.
fn open_window_with_app_id(yuna: &Yuna, app_id: &str) -> Client {
    let mut client = Client::connect_to_process(&yuna.wayland);
    let window = client.create_window();
    client.set_app_id_and_title(window, app_id, app_id);
    client.commit(window);
    client.roundtrip_with_process();
    client.ack(window);
    client.attach(window, 320, 240, RED);
    client.commit(window);
    client.roundtrip_with_process();
    client
}

/// Pluto's story, through `yuna msg --json subscribe window_opened`: a window opening is told
/// with its application id. A second subscriber, joining once that window exists, finds it in its
/// state, and is told opened only the window that opens after it. Text, without `--json`, is a
/// line for each message. Each ends, 0, when Yuna stops; one whose reader left ends then, 0,
/// quietly. `yuna msg request` with a subscription prints its state, and answers 0.
#[test]
fn plutos_subscriber_sees_a_window_open_with_its_app_id() {
    let yuna = Yuna::start("pluto-events", &["--output", "1920x1080@60,1"], &[]);
    let subscribe = |json: bool| {
        let mut arguments = vec!["subscribe", "window_opened"];
        if json {
            arguments.insert(0, "--json");
        }
        let mut child = msg_command(&arguments)
            .env("YUNA_SOCKET", &yuna.socket)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("yuna msg runs");
        let lines = lines_of(child.stdout.take().expect("its output"));
        (child, lines)
    };
    let (mut first, first_lines) = subscribe(true);
    let state = next_message(&first_lines, &yuna);
    assert_eq!(state["kind"], "state");
    assert_eq!(state["windows"], json!([]));
    assert_eq!(next_message(&first_lines, &yuna)["kind"], "synced");
    let pluto = open_window_with_app_id(&yuna, "org.example.Pluto");
    let opened = next_message(&first_lines, &yuna);
    assert_eq!(opened["kind"], "window_opened");
    assert_eq!(opened["app_id"], "org.example.Pluto");
    assert_eq!(opened["pid"], json!(std::process::id()));
    let pluto_id = opened["window"].clone();

    let (mut second, second_lines) = subscribe(true);
    let state = next_message(&second_lines, &yuna);
    assert_eq!(state["kind"], "state");
    assert_eq!(
        state["windows"][0]["id"], pluto_id,
        "its state holds the window"
    );
    assert_eq!(next_message(&second_lines, &yuna)["kind"], "synced");
    // Sent as a request, a subscription is answered by its state, printed as it came.
    let once = yuna.msg(&["request", r#"{"kind":"subscribe"}"#]);
    let (state, said) = printed(&once);
    assert_eq!(once.status.code(), Some(0), "{said}");
    assert_eq!(state["kind"], "state");
    assert_message_held(&state);
    let (mut text, text_lines) = subscribe(false);
    // A reader that leaves once it read a line: the next line yuna msg prints ends it, quietly,
    // at the latest the window that opens next.
    let mut leaving = msg_command(&["subscribe", "window_opened"])
        .env("YUNA_SOCKET", &yuna.socket)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("yuna msg runs");
    let mut first_line = String::new();
    let mut reader = BufReader::new(leaving.stdout.take().expect("its output"));
    reader.read_line(&mut first_line).expect("its first line");
    assert!(first_line.starts_with("state at event "), "{first_line}");
    drop(reader);
    let marker = open_window_with_app_id(&yuna, "org.example.After");
    let opened = next_message(&second_lines, &yuna);
    assert_eq!(
        opened["app_id"], "org.example.After",
        "the window of its state is never told opened"
    );
    assert_eq!(
        next_message(&first_lines, &yuna)["app_id"],
        "org.example.After"
    );
    let text_read: Vec<String> = (0..3)
        .map(|_| text_lines.recv_timeout(PATIENCE).expect("a line of text"))
        .collect();
    assert!(text_read[0].starts_with("state at event "), "{text_read:?}");
    assert_eq!(text_read[1], "synced: the events follow");
    assert!(text_read[2].starts_with("window_opened "), "{text_read:?}");
    assert!(
        text_read[2].contains("\"org.example.After\""),
        "{text_read:?}"
    );

    let left = leaving.wait().expect("yuna msg ends once its reader left");
    let mut said = String::new();
    let _ = leaving
        .stderr
        .take()
        .map(|mut stderr| stderr.read_to_string(&mut said));
    assert_eq!(left.code(), Some(0), "{said}");
    assert!(said.is_empty(), "a reader that left is quiet: {said}");

    drop((pluto, marker));
    yuna.stop();
    for child in [&mut first, &mut second, &mut text] {
        let status = child.wait().expect("yuna msg ends");
        let mut said = String::new();
        let _ = child
            .stderr
            .take()
            .map(|mut stderr| stderr.read_to_string(&mut said));
        assert_eq!(
            status.code(),
            Some(0),
            "yuna msg ends when Yuna does: {said}"
        );
    }
}

/// `yuna msg wait-window`: a window already there is found at once, its id printed, exit 0, a
/// timeout past what the clock counts being none; one that opens after it subscribed is found
/// then, with `--json` as `windows` gives it; none within its time, exit 1, nothing printed; a
/// usage error, exit 2, a timeout under a nanosecond among them.
#[test]
fn wait_window_finds_a_window_there_or_once_it_opens_or_times_out() {
    let yuna = Yuna::start(
        "wait-window",
        &["--output", "1920x1080@60,1"],
        &[("YUNA_LOG", "debug")],
    );
    let there = open_window_with_app_id(&yuna, "org.example.There");
    let windows = yuna.wait_for("the window", || {
        let windows = yuna.windows();
        (!windows.is_empty()).then_some(windows)
    });
    let there_id = windows[0]["id"].as_u64().expect("its id");
    let found = yuna.msg(&["wait-window", "--app-id", "org.example.There"]);
    assert_eq!(found.status.code(), Some(0), "{found:?}");
    assert_eq!(
        String::from_utf8_lossy(&found.stdout),
        format!("{there_id}\n")
    );
    let by_pid = yuna.msg(&[
        "wait-window",
        "--pid",
        &std::process::id().to_string(),
        "--timeout",
        "30",
    ]);
    assert_eq!(by_pid.status.code(), Some(0), "{by_pid:?}");
    assert_eq!(
        String::from_utf8_lossy(&by_pid.stdout),
        format!("{there_id}\n")
    );
    let far = yuna.msg(&[
        "wait-window",
        "--app-id",
        "org.example.There",
        "--timeout",
        "1e19",
    ]);
    assert_eq!(far.status.code(), Some(0), "{far:?}");
    assert_eq!(
        String::from_utf8_lossy(&far.stdout),
        format!("{there_id}\n")
    );

    let subscribed = |count: usize| {
        let log = fs::read_to_string(&yuna.log).unwrap_or_default();
        (log.matches("a program subscribed to the IPC socket")
            .count()
            >= count)
            .then_some(())
    };
    let waiting = msg_command(&[
        "--json",
        "wait-window",
        "--app-id",
        "org.example.Later",
        "--timeout",
        "60",
    ])
    .env("YUNA_SOCKET", &yuna.socket)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("yuna msg runs");
    yuna.wait_for("wait-window's subscription", || subscribed(3));
    let later = open_window_with_app_id(&yuna, "org.example.Later");
    let waited = waiting.wait_with_output().expect("yuna msg ends");
    assert_eq!(waited.status.code(), Some(0), "{waited:?}");
    let (window, _) = printed(&waited);
    assert_eq!(window["app_id"], "org.example.Later");
    assert_ne!(window["id"], json!(there_id));
    let example = &socket_contract::contract()["replies"]["windows"]["ok"]["windows"][0];
    if let Err(problems) = socket_contract::same_shape(example, &window) {
        panic!("not a window as windows gives it: {problems:?}");
    }

    let none = yuna.msg(&[
        "wait-window",
        "--app-id",
        "org.example.Never",
        "--timeout",
        "0.5",
    ]);
    let said = String::from_utf8_lossy(&none.stderr);
    assert_eq!(none.status.code(), Some(1), "{said}");
    assert!(none.stdout.is_empty());
    assert!(
        said.contains("no window of application id \"org.example.Never\""),
        "{said}"
    );
    let usage = yuna.msg(&["wait-window", "--timeout", "1"]);
    assert_eq!(usage.status.code(), Some(2));
    let too_short = yuna.msg(&["wait-window", "--app-id", "a", "--timeout", "1e-10"]);
    assert_eq!(too_short.status.code(), Some(2), "{too_short:?}");

    drop((there, later));
    yuna.stop();
}
