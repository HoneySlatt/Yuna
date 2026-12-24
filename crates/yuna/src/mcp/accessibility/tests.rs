//! What a call is told: names clipped on a character's boundary, plain words when a program is
//! not on its seat's bus, an application's walk cut by the wait not called complete, one not
//! answering said so; and a late reply of a walk never taken by the next.
//!
//! Then a seat's buses over real `dbus-daemon`s, the development shell's, served on a
//! compositor's loop as `yuna mcp` serves them: programs of the test's own on them, none of whose
//! mistakes ends a bus; a program that stops answering, skipped until it answers again; two walks
//! of one program sharing its calls in flight; a reply from another connection taken for none,
//! the bus's errors for a program that left taken; the session bus, which names the
//! accessibility bus and outlives it, each bus ending alone; both sockets checked before either
//! bus starts, and a bus that cannot start ending the other; and Yuna at rest once a bus ended
//! whose connection could be watched only in part.

use std::fs;
use std::os::fd::OwnedFd;

use serde_json::json;
use zbus::wire::{OwnedObjectPath, Variant};

use super::*;
use crate::Config;
use crate::dbus::{Body, INVALID_ARGS, UNKNOWN_METHOD};
use crate::mcp::protocol::Revision;

/// A call with no walk yet, its key `key`, on seat 2, filtering nothing.
fn tree_call(key: u64) -> TreeCall {
    TreeCall {
        key,
        id: json!(1),
        revision: Revision::Modern,
        reserved: 0,
        seat: SeatId(2),
        window: None,
        pid: None,
        filter: Filter::default(),
        max_nodes: MAX_NODES,
        wait_until: None,
        walk: None,
        last_end: None,
        last_found: None,
        seen: (0, 0),
        timer: None,
    }
}

/// An application embedded, its process known.
fn app() -> registry::App {
    registry::App {
        bus_name: ":1.4".to_owned(),
        root: "/root".to_owned(),
        pid: Some(42),
        pid_asked: false,
        woken_at: None,
    }
}

/// The error the bus answers a call with once its application left without a reply.
fn no_reply() -> Message {
    let mut call = Message::method_call(
        ":1.4",
        "/root",
        "org.a11y.atspi.Accessible",
        "GetChildren",
        Body::empty(),
    );
    call.serial = 9;
    Message::error(
        &call,
        "org.freedesktop.DBus.Error.NoReply",
        "Message recipient disconnected from message bus without replying",
    )
}

/// A walk cut at its deadline leaves calls in flight; the call walks again; the bus's late
/// error for the first walk's root, once its connection left, must not fail the second walk's
/// application, which answers.
#[test]
fn a_late_reply_of_a_cut_walk_never_reaches_the_next() {
    let mut calls = vec![tree_call(1)];
    let mut first = Walk::new(vec![(app(), Room::Open)], Filter::default(), 100);
    while first.next_call(0).is_some() {}
    first.cut_at_deadline();
    calls[0].walk = Some(UnderWay {
        serial: 1,
        walk: first,
        started: Instant::now(),
    });
    calls[0].walk = Some(UnderWay {
        serial: 2,
        walk: Walk::new(vec![(app(), Room::Open)], Filter::default(), 100),
        started: Instant::now(),
    });
    assert!(!deliver(
        &mut calls,
        (1, 1),
        0,
        0,
        Query::Children,
        &no_reply()
    ));
    let second = &calls[0].walk.as_ref().expect("a walk").walk;
    assert!(
        second.apps[0].failed.is_none(),
        "{:?}",
        second.apps[0].failed
    );
    // Its own replies, and none of another call's, are taken.
    assert!(!deliver(
        &mut calls,
        (2, 2),
        0,
        0,
        Query::Children,
        &no_reply()
    ));
    assert!(deliver(
        &mut calls,
        (1, 2),
        0,
        0,
        Query::Children,
        &no_reply()
    ));
    assert!(
        calls[0].walk.as_ref().expect("a walk").walk.apps[0]
            .failed
            .is_some()
    );
}

/// A walk cut by its call's wait's end gives half a tree: its applications are said to be cut,
/// never complete.
#[test]
fn a_walk_cut_by_the_waits_end_is_not_called_complete() {
    let call = tree_call(1);
    let unfinished = Walk::new(vec![(app(), Room::Open)], Filter::default(), 100);
    let found = call_result(&call, &unfinished, &[], &[], &[], false);
    assert_eq!(
        found.value["apps"][0]["status"],
        json!("cut at the wait's end")
    );
    let mut cut = Walk::new(vec![(app(), Room::Open)], Filter::default(), 100);
    cut.cut_at_wait();
    assert!(cut.is_done());
    let found = call_result(&call, &cut, &[], &[], &[], false);
    assert_eq!(
        found.value["apps"][0]["status"],
        json!("cut at the wait's end")
    );
}

/// A walk whose `count` nodes match, each with a name and a description of `text`, clipped as
/// a walk keeps them, under its one application's root.
fn walk_of_matches(count: usize, text: &str) -> Walk {
    let mut walk = Walk::new(vec![(app(), Room::Open)], Filter::default(), MAX_NODES);
    for index in 0..count {
        let mut node = reader::Node::default();
        node.path = format!("/node/{index}");
        node.depth = 2;
        node.name = Some(clipped(text));
        node.description = Some(clipped(text));
        node.candidate = true;
        walk.apps[0].nodes.push(node);
    }
    walk
}

/// The matching nodes stop before the one that would take the result's text block past
/// 1 MiB, `more` then true: 256 nodes of 1,000 control characters in each text cost some 3.6 MB.
/// Fewer, or shorter, are given whole.
#[test]
fn a_calls_nodes_stop_before_their_text_passes_its_bound() {
    use crate::mcp::tools::{MAX_TEXT_REPLY, text_block_cost};
    let call = tree_call(1);
    let worst = "\u{1}".repeat(2 * MAX_TEXT);
    let found = call_result(&call, &walk_of_matches(256, &worst), &[], &[], &[], false).value;
    let given = found["nodes"].as_array().map_or(0, Vec::len);
    let cost = text_block_cost(&found);
    let node = text_block_cost(&found["nodes"][0]);
    eprintln!("{given} nodes of {node} bytes, a text block of {cost}");
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    assert!(
        cost + node + 1 > MAX_TEXT_REPLY,
        "{cost}: one more node would have fitted"
    );
    assert!((1..256).contains(&given), "{given}");
    assert_eq!(found["more"], json!(true));
    assert_eq!(found["apps"][0]["nodes_visited"], json!(257));
    // Each node given is whole, its texts as the walk kept them.
    assert_eq!(found["nodes"][given - 1]["name"], json!(clipped(&worst)));

    let few = call_result(&call, &walk_of_matches(50, &worst), &[], &[], &[], false).value;
    assert_eq!(few["nodes"].as_array().map(Vec::len), Some(50));
    assert_eq!(few["more"], json!(false));
    let short = call_result(&call, &walk_of_matches(256, "Run"), &[], &[], &[], false).value;
    assert_eq!(short["nodes"].as_array().map(Vec::len), Some(256));
    assert_eq!(short["more"], json!(false));
    assert!(short.get("left_out_apps").is_none(), "{short}");
}

/// `count` windows of seat 2, all of process 42, the application's, their ids at their widest.
fn windows_of_the_app(count: u64) -> Vec<WindowDescription> {
    (0..count)
        .map(|n| WindowDescription {
            id: WindowId(u64::MAX - n),
            shell: yuna_types::WindowShell::Xdg,
            app_id: None,
            title: None,
            pid: Some(42),
            seat: SeatId(2),
            output: None,
            workspace_id: None,
            workspace: None,
            rect: None,
            place: None,
            motion_ends: None,
            focused: false,
            floating: false,
            fullscreen: false,
            minimised: false,
            unresponsive: false,
        })
        .collect()
}

/// A call's applications are cut by bytes too, given before its nodes: at their worst, 128
/// applications, each named, its toolkit and its failure 1,000 control characters, each listing
/// its process's 10,000 windows, Yuna's most, of the widest ids. They stop before the one that
/// would take the text block past 1 MiB, `left_out_apps` counting the rest, `more` true; the
/// nodes that match get no room left and are left out. Without a window of their own among their
/// process's 10,000, none is placed: a call that waits would go on.
#[test]
fn a_calls_applications_stop_before_their_text_passes_its_bound() {
    use crate::mcp::tools::{MAX_TEXT_REPLY, text_block_cost};
    let call = tree_call(1);
    let worst = "\u{1}".repeat(2 * MAX_TEXT);
    let mut walk = Walk::new(
        vec![(app(), Room::Open); registry::MAX_APPS],
        Filter::default(),
        MAX_NODES,
    );
    for app_walk in &mut walk.apps {
        app_walk.nodes[0].name = Some(clipped(&worst));
        app_walk.toolkit = Some(clipped(&worst));
        app_walk.failed = Some(clipped(&worst));
    }
    for index in 0..256 {
        let mut node = reader::Node::default();
        node.path = format!("/node/{index}");
        node.depth = 2;
        node.name = Some(clipped(&worst));
        node.candidate = true;
        walk.apps[0].nodes.push(node);
    }
    let windows = windows_of_the_app(crate::MAX_WINDOWS as u64);
    let found = call_result(&call, &walk, &windows, &[], &[], false);
    let value = &found.value;
    let given = value["apps"].as_array().map_or(0, Vec::len);
    let left_out = value["left_out_apps"].as_u64().unwrap_or(0) as usize;
    let cost = text_block_cost(value);
    let one_app = text_block_cost(&value["apps"][0]);
    eprintln!(
        "{given} applications of {one_app} bytes, a text block of {cost}; all of them would cost \
         {}",
        registry::MAX_APPS * (one_app + 1)
    );
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    assert!((1..registry::MAX_APPS).contains(&given), "{given}");
    assert_eq!(given + left_out, registry::MAX_APPS);
    assert_eq!(value["more"], json!(true));
    assert_eq!(value["nodes"], json!([]));
    assert!(!found.matched);
    // Each application given is whole: its windows, its texts as the walk kept them.
    let last = &value["apps"][given - 1];
    assert_eq!(
        last["windows"].as_array().map(Vec::len),
        Some(crate::MAX_WINDOWS)
    );
    assert_eq!(
        last["status"],
        json!(format!("failed: {}", clipped(&worst)))
    );

    // 128 applications of short texts and no window are given whole, beside their nodes.
    let mut plain = walk_of_matches(10, "Run");
    plain.apps.extend(
        Walk::new(
            vec![(app(), Room::Open); registry::MAX_APPS - 1],
            Filter::default(),
            MAX_NODES,
        )
        .apps,
    );
    let whole = call_result(&call, &plain, &[], &[], &[], false).value;
    assert_eq!(
        whole["apps"].as_array().map(Vec::len),
        Some(registry::MAX_APPS)
    );
    assert_eq!(whole["nodes"].as_array().map(Vec::len), Some(10));
    assert_eq!(whole["more"], json!(false));
    assert!(whole.get("left_out_apps").is_none(), "{whole}");
}

/// An application a walk did not ask, not answering, is told so in plain words: how many calls
/// still wait, and that it is walked once it answers. It visited no node.
#[test]
fn an_application_not_answering_is_said_so() {
    let call = tree_call(1);
    let walk = Walk::new(
        vec![(app(), Room::NotAnswering { owed: 7 })],
        Filter::default(),
        100,
    );
    assert!(walk.is_done());
    let found = call_result(&call, &walk, &[], &[], &[], false).value;
    let status = found["apps"][0]["status"].as_str().expect("a status");
    assert!(status.starts_with("not answering: 7 calls"), "{status}");
    assert!(status.contains("walked once it answers"), "{status}");
    assert_eq!(found["apps"][0]["nodes_visited"], json!(0));
}

#[test]
fn a_long_name_is_clipped_on_a_characters_boundary() {
    assert_eq!(clipped("Run"), "Run");
    let long = "é".repeat(MAX_TEXT + 5);
    let cut = clipped(&long);
    assert_eq!(cut.chars().count(), MAX_TEXT + 1);
    assert!(cut.ends_with('…'));
    assert_eq!(clipped(&"a".repeat(MAX_TEXT)), "a".repeat(MAX_TEXT));
}

#[test]
fn a_program_not_on_the_bus_is_told_plainly() {
    let seat = SeatId(2);
    let without = no_bus_message(seat, false);
    assert!(
        without.contains("seat 2 has no accessibility bus"),
        "{without}"
    );
    assert!(without.contains("accessibility: true"), "{without}");
    assert!(no_bus_message(seat, true).contains("starting"));
    let process = not_on_bus_message(seat, 4242, None);
    assert!(
        process.starts_with("process 4242 is not on seat 2's accessibility bus"),
        "{process}"
    );
    let window = not_on_bus_message(seat, 4242, Some(WindowId(7)));
    assert!(
        window.starts_with("window 7's process, 4242, is not on"),
        "{window}"
    );
}

/// Only the bus says a connection left: a `NameOwnerChanged` with no new owner from the bus names
/// it; the same signal from a program, or one naming a new owner, names none.
#[test]
fn only_the_bus_says_a_connection_left() {
    let signal = |sender: &str, new: &str| {
        let mut signal = Message::signal(
            BUS_PATH,
            BUS_INTERFACE,
            "NameOwnerChanged",
            Body::new("sss", &(":1.4", ":1.4", new)).expect("a body"),
        );
        signal.sender = Some(sender.to_owned());
        signal
    };
    assert_eq!(name_left(&signal(BUS_NAME, "")).as_deref(), Some(":1.4"));
    assert_eq!(name_left(&signal(":1.6", "")), None);
    assert_eq!(name_left(&signal(BUS_NAME, ":1.4")), None);
    let mut other = signal(BUS_NAME, "");
    other.member = Some("NameAcquired".to_owned());
    assert_eq!(name_left(&other), None);
}

/// The path the bus reserves: a message sent with it makes the bus disconnect its sender.
const LOCAL_PATH: &str = "/org/freedesktop/DBus/Local";

/// How long a step of a test over a real bus may take.
const PATIENCE: Duration = Duration::from_secs(10);

/// A seat's accessibility bus of the test's own, its session bus too when asked, on a compositor
/// of its own whose loop Yuna's accessibility runs on, as `yuna mcp`'s does; its daemons are
/// killed, and its folders removed, when it is dropped.
struct Bus {
    compositor: Compositor,
    accessibility: Accessibility,
    seat: SeatId,
    folder: PathBuf,
    /// The session bus's folder, when it was asked.
    session_folder: Option<PathBuf>,
    /// The seats whose bus ended, and why.
    ended: Vec<(SeatId, String)>,
    /// The calls answered, as `tools/call` gives them.
    answers: Vec<Value>,
}

/// A folder short enough for a bus's socket, which a Unix socket's 107 bytes bound.
fn short_folder(name: &str) -> PathBuf {
    let temp = std::env::temp_dir();
    let parent = if temp.as_os_str().len() <= 16 {
        temp
    } else {
        PathBuf::from("/tmp")
    };
    parent.join(format!("yuna-a11y-{name}-{}", std::process::id()))
}

impl Bus {
    /// A compositor and a seat, whose accessibility bus starts alone: not ready yet.
    fn starting(name: &str) -> Bus {
        let mut bus = Bus::compositor(name);
        let program = crate::dbus::find_daemon().expect("the development shell gives dbus-daemon");
        let daemon = bus
            .accessibility
            .start_daemon(
                bus.seat,
                BusKind::Accessibility,
                &program,
                BusFiles::in_folder(bus.folder.clone()),
                BTreeMap::new(),
                |log| fs::File::create(log).map(OwnedFd::from),
            )
            .expect("dbus-daemon starts");
        let address = unix_address(&bus.socket());
        bus.accessibility.add_bus(daemon, &address);
        bus
    }

    /// A compositor and a seat, whose two buses start as a program with accessibility starts
    /// them: not ready yet.
    fn both_starting(name: &str) -> Bus {
        let mut bus = Bus::compositor(name);
        let session = short_folder(&format!("{name}-session"));
        let _ = fs::remove_dir_all(&session);
        bus.session_folder = Some(session.clone());
        let folders = BusFolders {
            accessibility: bus.folder.clone(),
            session,
        };
        bus.accessibility
            .start_buses(bus.seat, folders, BTreeMap::new(), |log| {
                fs::File::create(log).map(OwnedFd::from)
            })
            .expect("the development shell gives dbus-daemon");
        bus
    }

    /// A compositor and a seat, with no bus yet.
    fn compositor(name: &str) -> Bus {
        let mut compositor = Compositor::new(Config {
            outputs: Vec::new(),
            listen: false,
            announce_owner_seat: false,
            ..Config::default()
        })
        .expect("the compositor starts");
        let seat = compositor.add_seat().expect("a seat");
        let accessibility = Accessibility::new(compositor.loop_handle());
        let folder = short_folder(name);
        let _ = fs::remove_dir_all(&folder);
        Bus {
            compositor,
            accessibility,
            seat,
            folder,
            session_folder: None,
            ended: Vec::new(),
            answers: Vec::new(),
        }
    }

    /// A seat whose accessibility bus is ready.
    fn ready(name: &str) -> Bus {
        let mut bus = Bus::starting(name);
        bus.run_until("the bus is ready", &mut [], |bus, _| {
            bus.is_ready(BusKind::Accessibility)
        });
        bus
    }

    /// Whether the seat's bus of `kind` is ready.
    fn is_ready(&self, kind: BusKind) -> bool {
        self.accessibility
            .buses
            .get(self.seat, kind)
            .is_some_and(|daemon| matches!(daemon.stage, Stage::Ready(_)))
    }

    /// The socket programs reach the bus through.
    fn socket(&self) -> PathBuf {
        self.folder.join("bus")
    }

    /// The applications embedded on the bus.
    fn apps(&self) -> Vec<registry::App> {
        self.accessibility
            .buses
            .accessibility
            .get(&self.seat)
            .map(|bus| bus.registry.apps().to_vec())
            .unwrap_or_default()
    }

    /// One round: Yuna's loop waits up to 10 ms, its accessibility serves what came, then each
    /// of `programs` writes, reads and answers what it was sent.
    fn round(&mut self, programs: &mut [&mut Program]) {
        self.compositor
            .dispatch(Some(Duration::from_millis(10)))
            .expect("a round");
        if self.accessibility.has_work() {
            let outcome = self.accessibility.service(&self.compositor);
            self.ended.extend(outcome.ended);
            self.answers.extend(
                outcome
                    .answers
                    .into_iter()
                    .map(|answer| answer.result.into_result(answer.revision)),
            );
        }
        for program in programs.iter_mut() {
            program.pump();
        }
    }

    /// Rounds until `done`, or [`PATIENCE`].
    fn run_until(
        &mut self,
        what: &str,
        programs: &mut [&mut Program],
        done: impl Fn(&Bus, &[&mut Program]) -> bool,
    ) {
        let until = Instant::now() + PATIENCE;
        while !done(self, programs) {
            assert!(
                Instant::now() < until,
                "{what}: not in {PATIENCE:?}; the buses ended: {:?}",
                self.ended
            );
            self.round(programs);
        }
    }

    /// Calls `accessibility` for the nodes whose name holds `name`, on the seat, and gives its
    /// answer, as `tools/call` gives it.
    fn find(&mut self, name: &str, programs: &mut [&mut Program]) -> Value {
        let call = AccessibilityCall {
            seat: self.seat.0,
            window: None,
            pid: None,
            name: Some(name.to_owned()),
            role: None,
            states: Vec::new(),
            max_nodes: None,
            wait_ms: 0,
        };
        if let Some(failed) =
            self.accessibility
                .call(&json!(1), Revision::Modern, 0, call, &self.compositor)
        {
            return failed.into_result(Revision::Modern);
        }
        self.run_until("the call is answered", programs, |bus, _| {
            !bus.answers.is_empty()
        });
        self.answers.remove(0)
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        // A daemon still there is the test's child: it is killed and reaped.
        for pid in self.accessibility.daemon_pids(self.seat) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            let _ = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty());
        }
        self.accessibility.stop();
        let _ = fs::remove_dir_all(&self.folder);
        if let Some(session) = &self.session_folder {
            let _ = fs::remove_dir_all(session);
        }
    }
}

/// A program of the test's own on a seat's bus. Sent a call, it answers as a toolkit whose
/// root, `/root`, a frame named "Fake", has the nodes `children`, each a button named "Press me"
/// with no child; it keeps every other message it reads.
struct Program {
    connection: Connection,
    children: Vec<String>,
    received: Vec<Message>,
    /// The calls it holds unanswered while it does not answer, as a program frozen by SIGSTOP:
    /// none while it answers.
    held: Option<Vec<Message>>,
    /// Why its connection ended, once it did.
    gone: Option<String>,
}

impl Program {
    fn connect(bus: &mut Bus, children: &[&str]) -> Program {
        let socket = bus.socket();
        Program::connect_at(bus, &socket, children)
    }

    /// A program on the bus whose socket is `socket`, the seat's session bus's say.
    fn connect_at(bus: &mut Bus, socket: &Path, children: &[&str]) -> Program {
        let mut program = Program {
            connection: Connection::connect(socket).expect("a connection"),
            children: children.iter().map(|path| (*path).to_owned()).collect(),
            received: Vec::new(),
            held: None,
            gone: None,
        };
        bus.run_until(
            "the program is named",
            &mut [&mut program],
            |_, programs| programs[0].connection.unique_name().is_some(),
        );
        program
    }

    /// Its unique name on the bus.
    fn name(&self) -> String {
        self.connection
            .unique_name()
            .expect("named by the bus")
            .to_owned()
    }

    /// Sends `message`, and gives its serial.
    fn send(&mut self, message: Message) -> u32 {
        self.connection.send(message).expect("the program sends")
    }

    /// The reply to its call `serial`, once it came.
    fn reply(&self, serial: u32) -> Option<&Message> {
        self.received
            .iter()
            .find(|message| message.reply_serial == Some(serial))
    }

    /// Writes what waits, reads what came, and answers the calls; its connection's end is kept.
    fn pump(&mut self) {
        if self.gone.is_some() {
            return;
        }
        let read = self
            .connection
            .flush()
            .and_then(|()| self.connection.read());
        match read {
            Ok(messages) => {
                for message in messages {
                    if message.kind == Kind::MethodCall
                        && let Some(held) = &mut self.held
                    {
                        held.push(message);
                    } else if message.kind == Kind::MethodCall {
                        let reply = self.answer(&message);
                        if let Err(error) = self.connection.send(reply) {
                            self.gone = Some(error.to_string());
                            return;
                        }
                    } else {
                        self.received.push(message);
                    }
                }
                if let Err(error) = self.connection.flush() {
                    self.gone = Some(error.to_string());
                }
            }
            Err(error) => self.gone = Some(error.to_string()),
        }
    }

    /// Answers again, the calls it held first, in the order they came.
    fn answer_again(&mut self) {
        for call in self.held.take().unwrap_or_default() {
            let reply = self.answer(&call);
            self.send(reply);
        }
    }

    /// Its answer to `call`, as a toolkit's.
    fn answer(&self, call: &Message) -> Message {
        let path = call.path.as_deref().unwrap_or_default();
        let root = path == "/root";
        let role = |name: &str| names::ROLES.iter().position(|role| *role == name);
        let body = match call.member.as_deref().unwrap_or_default() {
            "GetChildren" => {
                let own = self.name();
                let children: Vec<(String, OwnedObjectPath)> = if root {
                    self.children
                        .iter()
                        .map(|child| {
                            let path = OwnedObjectPath::try_from(child.as_str()).expect("a path");
                            (own.clone(), path)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Body::new("a(so)", &children)
            }
            "GetRole" => {
                let role = role(if root { "frame" } else { "button" }).expect("a role");
                Body::new("u", &u32::try_from(role).expect("a small number"))
            }
            "GetState" => Body::new("au", &[0_u32, 0_u32][..]),
            "GetExtents" => Body::new("(iiii)", &(10_i32, 20_i32, 30_i32, 40_i32)),
            "Get" => {
                let (_, property) = call.body::<(String, String)>("ss").expect("a property");
                let text = match (property.as_str(), root) {
                    ("Name", true) => "Fake",
                    ("Name", false) => "Press me",
                    ("ToolkitName", _) => "fake",
                    _ => "",
                };
                Body::new("v", &Variant::from(text))
            }
            _ => return Message::error(call, UNKNOWN_METHOD, "not a fake toolkit's"),
        };
        Message::method_return(call, body.expect("a body"))
    }
}

/// `Socket.<member>((so))` of the registry's root: `named`'s application, at `root`.
fn socket_call(member: &str, named: &str, root: &str) -> Message {
    let reference = (
        named.to_owned(),
        OwnedObjectPath::try_from(root).expect("a path"),
    );
    Message::method_call(
        registry::REGISTRY_NAME,
        registry::ROOT_PATH,
        "org.a11y.atspi.Socket",
        member,
        Body::new("(so)", &reference).expect("a body"),
    )
}

/// Whether every application on the bus has its process asked, so that a walk takes them all.
fn all_walkable(bus: &Bus) -> bool {
    let apps = bus.apps();
    !apps.is_empty() && apps.iter().all(|app| !app.pid_asked)
}

/// A program on a seat's bus speaks for its own connection alone. An `Embed` naming a name that
/// is no bus name, or another program's connection, is refused with `InvalidArgs`, and a
/// `NameOwnerChanged` it sends itself forgets nothing: it can neither make the bus disconnect
/// Yuna, which would end the bus for every program of the seat, nor hide another program. The
/// bus stays, and the other program's tree is walked; the bus's own `NameOwnerChanged` still
/// forgets an application whose connection left.
#[test]
fn a_program_on_the_bus_speaks_for_its_own_connection_alone() {
    let mut bus = Bus::ready("own");
    let daemon = bus.accessibility.daemon_pids(bus.seat);
    let mut toolkit = Program::connect(&mut bus, &["/root/button"]);
    let mut rogue = Program::connect(&mut bus, &[]);
    let toolkit_name = toolkit.name();
    // GTK 4 and Qt name their own connection.
    let embedded = toolkit.send(socket_call("Embed", &toolkit_name, "/root"));
    bus.run_until(
        "the toolkit is embedded",
        &mut [&mut toolkit],
        |_, programs| programs[0].reply(embedded).is_some(),
    );
    let (yuna, _) = toolkit
        .reply(embedded)
        .expect("a reply")
        .body::<(String, OwnedObjectPath)>("(so)")
        .expect("the registry's root");

    let not_a_name = rogue.send(socket_call("Embed", "x", "/r"));
    let another = rogue.send(socket_call("Embed", &toolkit_name, "/r"));
    let mut left = Message::signal(
        crate::dbus::BUS_PATH,
        BUS_INTERFACE,
        "NameOwnerChanged",
        Body::new("sss", &(&toolkit_name, &toolkit_name, "")).expect("a body"),
    );
    left.destination = Some(yuna.clone());
    rogue.send(left);
    // Yuna reads a connection's messages in order: its answer to this follows the rest.
    let ping = rogue.send(Message::method_call(
        &yuna,
        "/",
        "org.freedesktop.DBus.Peer",
        "Ping",
        Body::empty(),
    ));
    bus.run_until(
        "the rogue's calls are answered and every process known",
        &mut [&mut toolkit, &mut rogue],
        |bus, programs| programs[1].reply(ping).is_some() && all_walkable(bus),
    );

    let found = bus.find("press", &mut [&mut toolkit, &mut rogue]);
    assert_eq!(found["isError"], json!(false), "{found}");
    assert_eq!(
        text_json(&found)["nodes"][0]["name"],
        json!("Press me"),
        "{found}"
    );
    assert!(bus.ended.is_empty(), "{:?}", bus.ended);
    assert_eq!(bus.accessibility.daemon_pids(bus.seat), daemon);
    for (what, serial) in [("no bus name", not_a_name), ("another's", another)] {
        let reply = rogue.reply(serial).expect("a reply");
        assert_eq!(reply.kind, Kind::Error, "{what}");
        assert_eq!(reply.error_name.as_deref(), Some(INVALID_ARGS), "{what}");
    }
    let names: Vec<String> = bus.apps().into_iter().map(|app| app.bus_name).collect();
    assert_eq!(names, [toolkit_name]);

    // The toolkit leaves: the bus says so, and its application is forgotten.
    drop(toolkit);
    bus.run_until(
        "the application is forgotten",
        &mut [&mut rogue],
        |bus, _| bus.apps().is_empty(),
    );
    assert!(rogue.gone.is_none(), "{:?}", rogue.gone);
}

/// A toolkit that gives the bus's reserved path as a node's child costs that node alone: Yuna
/// never sends a call there, for which the bus would disconnect it and end the seat's bus; the
/// application's other nodes are walked, and the bus stays.
#[test]
fn a_node_at_the_buss_reserved_path_costs_that_node_alone() {
    let mut bus = Bus::ready("local");
    let daemon = bus.accessibility.daemon_pids(bus.seat);
    let mut toolkit = Program::connect(&mut bus, &[LOCAL_PATH, "/root/button"]);
    // An empty name is the sender's, as registryd takes it.
    let embedded = toolkit.send(socket_call("Embed", "", "/root"));
    bus.run_until(
        "the toolkit is embedded and its process known",
        &mut [&mut toolkit],
        |bus, programs| programs[0].reply(embedded).is_some() && all_walkable(bus),
    );

    let found = bus.find("press", &mut [&mut toolkit]);
    assert_eq!(found["isError"], json!(false), "{found}");
    let found = text_json(&found);
    assert_eq!(found["nodes"][0]["name"], json!("Press me"), "{found}");
    assert_eq!(found["apps"][0]["status"], json!("complete"), "{found}");
    assert!(bus.ended.is_empty(), "{:?}", bus.ended);
    assert_eq!(bus.accessibility.daemon_pids(bus.seat), daemon);
    assert!(toolkit.gone.is_none(), "{:?}", toolkit.gone);
}

/// When Yuna's connection to a bus has its first source and its second cannot be made, as when
/// a descriptor cannot be copied past the process's limit, the first is removed with it: the bus
/// ends, and Yuna rests, rather than wake for ever on the socket its daemon's end leaves
/// readable.
#[test]
fn a_connection_whose_second_source_fails_leaves_yuna_at_rest() {
    let mut bus = Bus::starting("watch");
    // The daemon's pidfd and address are watched; the connection's first source is made, its
    // second refused.
    bus.accessibility.watches_before_failure.set(Some(1));
    bus.run_until("the bus ends", &mut [], |bus, _| !bus.ended.is_empty());
    assert!(
        bus.ended[0].1.contains("a source the test refused"),
        "{:?}",
        bus.ended
    );
    for _ in 0..3 {
        let before = bus.compositor.counters().wakeups;
        bus.compositor
            .dispatch(Some(Duration::from_millis(200)))
            .expect("a round");
        assert_eq!(
            bus.compositor.counters().wakeups,
            before,
            "Yuna woke at rest: {:?}",
            bus.compositor.rest_counts()
        );
        assert!(!bus.accessibility.has_work());
    }
}

/// The JSON of a call's result, given once, as its text block (ADR-0178).
fn text_json(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().expect("a text block");
    serde_json::from_str(text).expect("the text is JSON")
}

/// The stuck calls, every application's, of the seat's accessibility bus.
fn stuck(bus: &Bus) -> usize {
    bus.accessibility.buses.accessibility[&bus.seat]
        .flights
        .stuck()
}

/// The status of each application of a call's result, in the order they embedded: the test's
/// programs are all the test's own process, told apart by their order alone.
fn statuses(found: &Value) -> Vec<String> {
    text_json(found)["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|app| app["status"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Two programs stop answering, as a program frozen by SIGSTOP: a first call waits for them up
/// to the deadline, and their calls still waiting become theirs, stuck, out of the bus's count. A
/// second call asks them nothing, says they are not answering, and answers at once. One leaves
/// the bus: its stuck calls are forgotten. The other answers again: its stuck calls are released
/// by its replies, and it is walked whole.
#[test]
fn a_program_that_stops_answering_is_skipped_until_it_answers() {
    let mut bus = Bus::ready("stuck");
    let mut staying = Program::connect(&mut bus, &["/root/button"]);
    let mut leaving = Program::connect(&mut bus, &["/root/button"]);
    let mut serials = Vec::new();
    for program in [&mut staying, &mut leaving] {
        let name = program.name();
        serials.push(program.send(socket_call("Embed", &name, "/root")));
    }
    bus.run_until(
        "both are embedded and their processes known",
        &mut [&mut staying, &mut leaving],
        |bus, programs| {
            programs[0].reply(serials[0]).is_some()
                && programs[1].reply(serials[1]).is_some()
                && bus.apps().len() == 2
                && all_walkable(bus)
                && all_answered(bus)
        },
    );
    staying.held = Some(Vec::new());
    leaving.held = Some(Vec::new());

    let began = Instant::now();
    let first = bus.find("press", &mut [&mut staying, &mut leaving]);
    let took = began.elapsed();
    assert!(took >= APP_DEADLINE, "{took:?}");
    assert_eq!(
        statuses(&first),
        ["no answer within 3 s", "no answer within 3 s"],
        "{first}"
    );
    // On a loaded machine, a call sent well after the walk began has its own deadline later than the
    // walk's, and one just sent is still on its way to its program.
    bus.run_until(
        "the calls left are read by their programs, and overdue",
        &mut [&mut staying, &mut leaving],
        |bus, programs| {
            let held = |program: &Program| program.held.as_ref().map_or(0, Vec::len);
            let flights = &bus.accessibility.buses.accessibility[&bus.seat].flights;
            stuck(bus) == programs.iter().map(|program| held(program)).sum::<usize>()
                && programs.iter().all(|program| {
                    let room = flights.room(&program.name(), Instant::now());
                    matches!(room, Room::NotAnswering { .. })
                })
        },
    );
    let held = stuck(&bus);
    assert!(held > 0);
    assert_eq!(
        bus.accessibility.buses.accessibility[&bus.seat]
            .flights
            .in_flight(),
        0
    );

    let began = Instant::now();
    let second = bus.find("press", &mut [&mut staying, &mut leaving]);
    let took = began.elapsed();
    assert!(took < APP_DEADLINE, "{took:?}");
    for status in statuses(&second) {
        assert!(status.starts_with("not answering: "), "{second}");
    }
    assert_eq!(text_json(&second)["nodes"], json!([]), "{second}");

    // One leaves: the bus says so, and its stuck calls are forgotten.
    let left = leaving.held.as_ref().map_or(0, Vec::len);
    drop(leaving);
    bus.run_until(
        "the program that left is forgotten",
        &mut [&mut staying],
        |bus, _| bus.apps().len() == 1 && stuck(bus) == held - left,
    );
    // The other answers what it held: its stuck calls are released.
    staying.answer_again();
    bus.run_until("its stuck calls released", &mut [&mut staying], |bus, _| {
        stuck(bus) == 0
    });
    let third = bus.find("press", &mut [&mut staying]);
    assert_eq!(statuses(&third), ["complete"], "{third}");
    assert_eq!(
        text_json(&third)["nodes"][0]["name"],
        json!("Press me"),
        "{third}"
    );
    assert!(bus.ended.is_empty(), "{:?}", bus.ended);
}

/// The calls of walks waiting for a reply on the seat's accessibility bus, in flight and stuck:
/// one application's, when only one is on the bus.
fn calls_waiting(bus: &Bus) -> usize {
    bus.accessibility.buses.accessibility[&bus.seat]
        .daemon
        .pending
        .values()
        .filter(|pending| matches!(pending, Pending::Walk { .. } | Pending::Stuck(_)))
        .count()
}

/// The serials of the calls of walks waiting for a reply on the seat's accessibility bus.
fn walk_serials(bus: &Bus) -> Vec<u32> {
    let mut serials: Vec<u32> = bus.accessibility.buses.accessibility[&bus.seat]
        .daemon
        .pending
        .iter()
        .filter(|(_, pending)| matches!(pending, Pending::Walk { .. } | Pending::Stuck(_)))
        .map(|(serial, _)| *serial)
        .collect();
    serials.sort_unstable();
    serials
}

/// A call of `accessibility` on the bus's seat for the nodes whose name holds "press", answered
/// at once or after one walk.
fn press_call(bus: &mut Bus, id: u64) {
    let call = AccessibilityCall {
        seat: bus.seat.0,
        window: None,
        pid: None,
        name: Some("press".to_owned()),
        role: None,
        states: Vec::new(),
        max_nodes: None,
        wait_ms: 0,
    };
    let refused = bus
        .accessibility
        .call(&json!(id), Revision::Modern, 0, call, &bus.compositor);
    assert!(refused.is_none(), "{refused:?}");
}

/// Whether every call Yuna made on the seat's accessibility bus has its reply, what it asks of a
/// program that embeds included: one still on its way would be taken for a walk's by a program that
/// holds its calls from then on.
fn all_answered(bus: &Bus) -> bool {
    bus.accessibility.buses.accessibility[&bus.seat]
        .daemon
        .pending
        .is_empty()
}

/// A program of the test's own, embedded on the bus with `children` under its root, its process
/// known, so that a walk takes it.
fn embedded(bus: &mut Bus, children: &[&str]) -> Program {
    let mut toolkit = Program::connect(bus, children);
    let name = toolkit.name();
    let embedded = toolkit.send(socket_call("Embed", &name, "/root"));
    bus.run_until(
        "the toolkit is embedded and its process known",
        &mut [&mut toolkit],
        |bus, programs| {
            programs[0].reply(embedded).is_some() && all_walkable(bus) && all_answered(bus)
        },
    );
    toolkit
}

/// Two calls walk one application at once: its calls waiting for a reply, both walks' together,
/// never pass [`reader::IN_FLIGHT_PER_APP`], and both walks end whole.
#[test]
fn two_walks_of_one_application_share_its_calls_in_flight() {
    let mut bus = Bus::ready("two-walks");
    let children: Vec<String> = (0..100).map(|n| format!("/root/c{n}")).collect();
    let children: Vec<&str> = children.iter().map(String::as_str).collect();
    let mut toolkit = embedded(&mut bus, &children);
    press_call(&mut bus, 1);
    press_call(&mut bus, 2);
    let mut most = 0;
    let until = Instant::now() + PATIENCE;
    while bus.answers.len() < 2 {
        assert!(Instant::now() < until, "the calls: not in {PATIENCE:?}");
        bus.round(&mut [&mut toolkit]);
        // What Yuna sent this round, whose replies it has not read yet.
        most = most.max(calls_waiting(&bus));
    }
    assert_eq!(
        most,
        reader::IN_FLIGHT_PER_APP,
        "the most calls waiting on one application at once"
    );
    for answer in &bus.answers {
        assert_eq!(statuses(answer), ["complete"], "{answer}");
        assert_eq!(
            text_json(answer)["nodes"].as_array().map(Vec::len),
            Some(100),
            "{answer}"
        );
    }
}

/// A reply to Yuna's call `serial`, from the connection `sender`.
fn reply_from(sender: &str, serial: u32) -> Message {
    let mut call = Message::method_call(
        ":1.4",
        "/root",
        "org.a11y.atspi.Accessible",
        "GetRole",
        Body::empty(),
    );
    call.serial = serial;
    let mut reply = Message::method_return(&call, Body::new("u", &7_u32).expect("a body"));
    reply.sender = Some(sender.to_owned());
    reply
}

/// `message` read from the seat's accessibility bus, as Yuna reads it.
fn take_message(bus: &mut Bus, message: Message) {
    let seat = bus.seat;
    bus.accessibility
        .handle_accessibility_message(seat, message, &mut Outcome::default());
}

/// A reply is taken only from the connection its call went to, or from the bus, which answers
/// for a callee that left: one with the right serial from another connection releases nothing,
/// neither a walk's call in flight nor a stuck call. dbus-daemon refuses a reply nobody asked
/// for; Yuna's count does not lean on it.
#[test]
fn a_reply_from_another_connection_releases_nothing() {
    let mut bus = Bus::ready("sender");
    let mut toolkit = embedded(&mut bus, &["/root/button"]);
    toolkit.held = Some(Vec::new());
    press_call(&mut bus, 1);
    bus.run_until(
        "the walk's calls reach the toolkit",
        &mut [&mut toolkit],
        |bus, programs| {
            let held = programs[0].held.as_ref().map_or(0, Vec::len);
            held > 0 && held == calls_waiting(bus)
        },
    );
    let waiting = walk_serials(&bus);
    let counts = |bus: &Bus| {
        let flights = &bus.accessibility.buses.accessibility[&bus.seat].flights;
        (flights.in_flight(), flights.stuck())
    };
    let before = counts(&bus);
    assert_eq!(before, (waiting.len(), 0));
    for &serial in &waiting {
        take_message(&mut bus, reply_from(":1.99", serial));
    }
    assert_eq!(walk_serials(&bus), waiting);
    assert_eq!(counts(&bus), before);

    // Cancelled, its call's calls are the toolkit's stuck calls: another's reply releases none.
    bus.accessibility.cancel(&json!(1));
    assert_eq!(counts(&bus), (0, waiting.len()));
    for &serial in &waiting {
        take_message(&mut bus, reply_from(":1.99", serial));
    }
    assert_eq!(walk_serials(&bus), waiting);
    assert_eq!(stuck(&bus), waiting.len());
    // The bus's error, as for a callee that left, releases one.
    let mut left = no_reply();
    left.reply_serial = Some(waiting[0]);
    left.sender = Some(BUS_NAME.to_owned());
    take_message(&mut bus, left);
    assert_eq!(stuck(&bus), waiting.len() - 1);
    // The toolkit's own replies release the rest.
    toolkit.answer_again();
    bus.run_until("its stuck calls released", &mut [&mut toolkit], |bus, _| {
        stuck(bus) == 0
    });
}

/// A program that leaves with a walk's calls still waiting has them answered by the bus, with
/// errors whose sender is the bus: the walk takes them at once, rather than at its deadline, says
/// the program failed, and nothing stays counted against it.
#[test]
fn a_program_that_leaves_has_its_calls_answered_by_the_bus() {
    let mut bus = Bus::ready("leaves");
    let mut toolkit = embedded(&mut bus, &["/root/button"]);
    toolkit.held = Some(Vec::new());
    let began = Instant::now();
    press_call(&mut bus, 1);
    bus.run_until(
        "the walk's calls reach the toolkit",
        &mut [&mut toolkit],
        |bus, programs| {
            let held = programs[0].held.as_ref().map_or(0, Vec::len);
            held > 0 && held == calls_waiting(bus)
        },
    );
    drop(toolkit);
    bus.run_until("the call is answered", &mut [], |bus, _| {
        !bus.answers.is_empty()
    });
    let took = began.elapsed();
    assert!(took < APP_DEADLINE, "{took:?}");
    let status = &statuses(&bus.answers[0])[0];
    assert!(status.starts_with("failed: "), "{status}");
    // The walk may end at the daemon's first error, the others still on their way: each comes,
    // and nothing stays counted.
    bus.run_until("every call answered by the bus", &mut [], |bus, _| {
        let flights = &bus.accessibility.buses.accessibility[&bus.seat].flights;
        calls_waiting(bus) == 0 && (flights.in_flight(), flights.stuck()) == (0, 0)
    });
}

/// A seat whose session bus's socket would pass a Unix socket's address, its accessibility bus's
/// not, `seat-<id>.session` being 3 bytes longer than `seat-<id>.a11y`: neither daemon starts,
/// and the start says why.
#[test]
fn both_sockets_are_checked_before_either_bus_starts() {
    let mut bus = Bus::compositor("paths");
    // The accessibility bus's socket, `<folder>/<padding>/seat-2.a11y/bus`, at the longest a
    // Unix socket's address holds.
    let unpadded = bus.folder.join("seat-2.a11y").join("bus").as_os_str().len() + 1;
    let parent = bus.folder.join("p".repeat(bus::MAX_SOCKET_PATH - unpadded));
    fs::create_dir_all(&parent).expect("the parent folder");
    let folders = BusFolders {
        accessibility: parent.join("seat-2.a11y"),
        session: parent.join("seat-2.session"),
    };
    assert_eq!(
        folders.accessibility.join("bus").as_os_str().len(),
        bus::MAX_SOCKET_PATH
    );
    let refused = bus
        .accessibility
        .start_buses(bus.seat, folders.clone(), BTreeMap::new(), |log| {
            fs::File::create(log).map(OwnedFd::from)
        })
        .expect_err("the session bus's socket is too long");
    assert!(refused.starts_with("the session bus's socket"), "{refused}");
    assert!(bus.accessibility.daemon_pids(bus.seat).is_empty());
    assert_eq!(bus.accessibility.bus_state(bus.seat), BusState::Absent);
    assert!(!folders.accessibility.exists());
}

/// When a seat's second bus cannot start once its first did, as when a descriptor cannot be
/// copied past the process's limit, the first is ended for that reason; once its end is read,
/// the next start starts both.
#[test]
fn a_bus_that_cannot_start_ends_the_other_and_the_next_start_starts_both() {
    let mut bus = Bus::compositor("rollback");
    let session = short_folder("rollback-session");
    let _ = fs::remove_dir_all(&session);
    bus.session_folder = Some(session.clone());
    let folders = BusFolders {
        accessibility: bus.folder.clone(),
        session,
    };
    let log = |log: &Path| fs::File::create(log).map(OwnedFd::from);
    // The accessibility bus's pidfd and address are watched; the session bus's pidfd is refused.
    bus.accessibility.watches_before_failure.set(Some(2));
    let refused = bus
        .accessibility
        .start_buses(bus.seat, folders.clone(), BTreeMap::new(), log)
        .expect_err("the session bus cannot be watched");
    assert!(refused.contains("a source the test refused"), "{refused}");
    let first = bus.accessibility.daemon_pids(bus.seat);
    assert_eq!(first.len(), 1);
    assert!(
        matches!(
            bus.accessibility.bus_state(bus.seat),
            BusState::Ending(reason) if reason.contains("session bus could not start")
        ),
        "{:?}",
        bus.accessibility.bus_state(bus.seat)
    );
    bus.run_until("the accessibility bus is ended", &mut [], |bus, _| {
        bus.accessibility.bus_state(bus.seat) == BusState::Absent
    });
    assert_eq!(bus.ended.len(), 1, "{:?}", bus.ended);
    assert!(
        bus.ended[0].1.contains("session bus could not start"),
        "{:?}",
        bus.ended
    );
    assert!(bus.accessibility.daemon_pids(bus.seat).is_empty());

    bus.accessibility
        .start_buses(bus.seat, folders, BTreeMap::new(), log)
        .expect("both buses start");
    bus.run_until("both buses are ready", &mut [], |bus, _| {
        matches!(
            bus.accessibility.bus_state(bus.seat),
            BusState::Ready { .. }
        )
    });
    let daemons = bus.accessibility.daemon_pids(bus.seat);
    assert_eq!(daemons.len(), 2);
    assert_ne!(daemons[0], first[0]);
}

/// A seat's two buses start together; a program on the session bus is told that accessibility
/// is on and where the accessibility bus is. The accessibility bus's daemon killed, the session
/// bus stays, the same daemon, and names the same address; the next start starts the
/// accessibility bus alone.
#[test]
fn the_session_bus_names_the_accessibility_bus_and_outlives_it() {
    let mut bus = Bus::both_starting("session");
    bus.run_until("both buses are ready", &mut [], |bus, _| {
        matches!(
            bus.accessibility.bus_state(bus.seat),
            BusState::Ready { .. }
        )
    });
    let BusState::Ready {
        accessibility,
        session,
    } = bus.accessibility.bus_state(bus.seat)
    else {
        panic!("the buses are not ready");
    };
    assert_eq!(accessibility, unix_address(&bus.socket()));
    let session_folder = bus.session_folder.clone().expect("a session bus");
    assert_eq!(session, unix_address(&session_folder.join("bus")));
    let mut program = Program::connect_at(&mut bus, &session_folder.join("bus"), &[]);
    let asks = |program: &mut Program| {
        let enabled = program.send(Message::method_call(
            session::STATUS_NAME,
            "/org/a11y/bus",
            registry::PROPERTIES,
            "Get",
            Body::new("ss", &("org.a11y.Status", "IsEnabled")).expect("a body"),
        ));
        let address = program.send(Message::method_call(
            session::STATUS_NAME,
            "/org/a11y/bus",
            "org.a11y.Bus",
            "GetAddress",
            Body::empty(),
        ));
        (enabled, address)
    };
    let (enabled, address) = asks(&mut program);
    bus.run_until("both are answered", &mut [&mut program], |_, programs| {
        programs[0].reply(enabled).is_some() && programs[0].reply(address).is_some()
    });
    let value = program
        .reply(enabled)
        .expect("a reply")
        .body::<zbus::wire::OwnedVariant>("v")
        .expect("a variant");
    assert_eq!(*value, Variant::from(true));
    let named = program
        .reply(address)
        .expect("a reply")
        .body::<String>("s")
        .expect("an address");
    assert_eq!(named, accessibility);

    let accessibility_daemon = bus
        .accessibility
        .buses
        .get(bus.seat, BusKind::Accessibility)
        .expect("the accessibility bus")
        .pid;
    let session_daemon = bus
        .accessibility
        .buses
        .get(bus.seat, BusKind::Session)
        .expect("the session bus")
        .pid;
    rustix::process::kill_process(accessibility_daemon, rustix::process::Signal::KILL)
        .expect("SIGKILL is sent");
    bus.run_until(
        "the accessibility bus is gone",
        &mut [&mut program],
        |bus, _| bus.accessibility.bus_state(bus.seat) == BusState::Absent,
    );
    assert_eq!(bus.ended.len(), 1, "{:?}", bus.ended);
    // Its connection's end or its daemon's, whichever Yuna read first.
    assert!(
        bus.ended[0].1.contains("accessibility bus") && bus.ended[0].1.contains("signal 9"),
        "{:?}",
        bus.ended
    );
    assert!(!bus.socket().exists());
    assert!(bus.is_ready(BusKind::Session));
    assert_eq!(bus.accessibility.daemon_pids(bus.seat), [session_daemon]);
    let (enabled, address) = asks(&mut program);
    bus.run_until(
        "both are answered again",
        &mut [&mut program],
        |_, programs| programs[0].reply(enabled).is_some() && programs[0].reply(address).is_some(),
    );
    let named = program
        .reply(address)
        .expect("a reply")
        .body::<String>("s")
        .expect("an address");
    assert_eq!(named, accessibility);
    assert!(program.gone.is_none(), "{:?}", program.gone);

    // Started again on demand: the accessibility bus alone, at the same address.
    let folders = BusFolders {
        accessibility: bus.folder.clone(),
        session: session_folder,
    };
    bus.accessibility
        .start_buses(bus.seat, folders, BTreeMap::new(), |log| {
            fs::File::create(log).map(OwnedFd::from)
        })
        .expect("the accessibility bus starts again");
    bus.run_until(
        "both buses are ready again",
        &mut [&mut program],
        |bus, _| {
            matches!(
                bus.accessibility.bus_state(bus.seat),
                BusState::Ready { .. }
            )
        },
    );
    assert_eq!(
        bus.accessibility.bus_state(bus.seat),
        BusState::Ready {
            accessibility,
            session
        }
    );
    let daemons = bus.accessibility.daemon_pids(bus.seat);
    assert_eq!(daemons.len(), 2);
    assert_eq!(daemons[1], session_daemon);
    assert_ne!(daemons[0], accessibility_daemon);
    assert!(program.gone.is_none(), "{:?}", program.gone);
}

/// A seat's session bus whose daemon ends is forgotten alone, its socket removed: the
/// accessibility bus stays, the same daemon, and its calls go on; the next start starts the
/// session bus alone.
#[test]
fn a_session_bus_that_ends_is_forgotten_alone_and_starts_again() {
    let mut bus = Bus::both_starting("session-ends");
    bus.run_until("both buses are ready", &mut [], |bus, _| {
        matches!(
            bus.accessibility.bus_state(bus.seat),
            BusState::Ready { .. }
        )
    });
    let ready = bus.accessibility.bus_state(bus.seat);
    let daemon_of = |bus: &Bus, kind: BusKind| {
        bus.accessibility
            .buses
            .get(bus.seat, kind)
            .map(|daemon| daemon.pid)
    };
    let accessibility_daemon = daemon_of(&bus, BusKind::Accessibility).expect("its daemon");
    let session_daemon = daemon_of(&bus, BusKind::Session).expect("its daemon");
    let session_folder = bus.session_folder.clone().expect("a session bus");
    rustix::process::kill_process(session_daemon, rustix::process::Signal::KILL)
        .expect("SIGKILL is sent");
    bus.run_until("the session bus is gone", &mut [], |bus, _| {
        bus.accessibility.bus_state(bus.seat) == BusState::Absent
    });
    assert_eq!(bus.ended.len(), 1, "{:?}", bus.ended);
    assert!(
        bus.ended[0].1.contains("session bus") && bus.ended[0].1.contains("signal 9"),
        "{:?}",
        bus.ended
    );
    assert!(!session_folder.join("bus").exists());
    assert!(bus.is_ready(BusKind::Accessibility));
    assert_eq!(
        daemon_of(&bus, BusKind::Accessibility),
        Some(accessibility_daemon)
    );
    // A call on the accessibility bus is answered, with no application on it.
    let found = bus.find("press", &mut []);
    assert_eq!(found["isError"], json!(false), "{found}");

    let folders = BusFolders {
        accessibility: bus.folder.clone(),
        session: session_folder,
    };
    bus.accessibility
        .start_buses(bus.seat, folders, BTreeMap::new(), |log| {
            fs::File::create(log).map(OwnedFd::from)
        })
        .expect("the session bus starts again");
    bus.run_until("both buses are ready again", &mut [], |bus, _| {
        matches!(
            bus.accessibility.bus_state(bus.seat),
            BusState::Ready { .. }
        )
    });
    assert_eq!(bus.accessibility.bus_state(bus.seat), ready);
    assert_eq!(
        daemon_of(&bus, BusKind::Accessibility),
        Some(accessibility_daemon)
    );
    assert_ne!(daemon_of(&bus, BusKind::Session), Some(session_daemon));
}

/// A walk of Chromium's tree as it came at scale 1.5 (`placement/tests.rs`): its window's node,
/// the view that holds its page, its web document and the page's button, which matches.
fn chromium_walk() -> Walk {
    let mut walk = Walk::new(vec![(app(), Room::Open)], Filter::default(), MAX_NODES);
    let nodes = [
        (1, Some(0), 23, (0, 0, 636, 708), false),
        (2, Some(1), 39, (10, 153, 616, 545), false),
        (3, Some(2), names::DOCUMENT_WEB, (15, 229, 924, 818), false),
        (4, Some(3), 43, (315, 499, 360, 120), true),
    ];
    for (depth, parent, role, extents, candidate) in nodes {
        let mut node = reader::Node::default();
        node.path = format!("/node/{depth}");
        node.depth = depth;
        node.parent = parent;
        node.top = (depth > 1).then_some(1);
        node.role = Some(role);
        node.extents = Some(extents);
        node.candidate = candidate;
        walk.apps[0].nodes.push(node);
    }
    walk
}

/// Its one window, tiled on output 1 of seat 2, at x 1920: 616 × 688 drawn at (1936, 16), a
/// 10-unit border around it in its surface.
fn chromiums_window() -> (
    Vec<WindowDescription>,
    Vec<OutputDescription>,
    Vec<WindowFrame>,
) {
    let mut window = windows_of_the_app(1).remove(0);
    window.id = WindowId(1);
    window.output = Some(OutputId(1));
    window.rect = Some(yuna_types::Rect {
        x: 1936.0,
        y: 16.0,
        w: 616.0,
        h: 688.0,
    });
    let output = OutputDescription {
        id: OutputId(1),
        seat: SeatId(2),
        name: "HEADLESS-1".to_owned(),
        mode: crate::OutputMode::default(),
        rect: yuna_types::Rect {
            x: 1920.0,
            y: 0.0,
            w: 1280.0,
            h: 720.0,
        },
    };
    let frame = WindowFrame {
        id: WindowId(1),
        geometry_offset: (10.0, 10.0),
        geometry_size: (616.0, 688.0),
        surface_size: Some((636.0, 708.0)),
        client_scale: 1.5,
    };
    (vec![window], vec![output], vec![frame])
}

/// A node is placed on its output from its window's units and its document's: Chromium's
/// button, laid at (200, 180) in its page, which starts 143 units down the window, is at
/// (16 + 200, 16 + 323) on its output, 240 × 80.
#[test]
fn a_node_is_placed_from_its_windows_units_and_its_documents() {
    let call = tree_call(1);
    let (windows, outputs, frames) = chromiums_window();
    let found = call_result(&call, &chromium_walk(), &windows, &outputs, &frames, false).value;
    let node = &found["nodes"][0];
    assert_eq!(node["window"], json!(1), "{found}");
    let rect = &node["rect"];
    let near = |key: &str, expected: f64| {
        let value = rect[key].as_f64().unwrap_or(f64::NAN);
        assert!((value - expected).abs() <= 0.5, "{key}: {rect}");
    };
    near("x", 216.0);
    near("y", 339.0);
    near("width", 240.0);
    near("height", 80.0);
    assert!(node.get("no_rect").is_none(), "{node}");
}

/// A node with no rectangle says why: its window's units unknown, its document's, its window not
/// drawn, its program without a window.
#[test]
fn a_node_without_a_rectangle_says_why() {
    let call = tree_call(1);
    let reason = |walk: &Walk, windows: &[WindowDescription], frames: &[WindowFrame]| {
        let (_, outputs, _) = chromiums_window();
        let found = call_result(&call, walk, windows, &outputs, frames, false).value;
        let node = &found["nodes"][0];
        assert!(node["rect"].is_null(), "{found}");
        node["no_rect"].as_str().expect("a reason").to_owned()
    };
    let (windows, _, frames) = chromiums_window();

    let mut wrong_window = chromium_walk();
    wrong_window.apps[0].nodes[1].extents = Some((0, 0, 700, 700));
    let why = reason(&wrong_window, &windows, &frames);
    assert!(why.starts_with("units unknown: its window's node"), "{why}");

    let mut wrong_document = chromium_walk();
    wrong_document.apps[0].nodes[3].extents = Some((15, 229, 900, 818));
    let why = reason(&wrong_document, &windows, &frames);
    assert!(why.starts_with("units unknown: its web document"), "{why}");

    let mut hidden = windows.clone();
    hidden[0].rect = None;
    let why = reason(&chromium_walk(), &hidden, &frames);
    assert_eq!(why, NOT_SHOWN_YET);

    assert_eq!(reason(&chromium_walk(), &[], &frames), NO_WINDOW);
    let why = reason(&chromium_walk(), &windows, &[]);
    assert_eq!(why, "its window has not drawn yet");
}

/// A call that waits goes on waiting while its only matches have no rectangle, which a later
/// walk may give: units unknown while a window settles, no window yet, a window not yet shown,
/// extents not yet answered. A match placed, or one no later walk places, ends it.
#[test]
fn a_waiting_call_waits_on_while_its_matches_are_not_placed() {
    let call = tree_call(1);
    let (windows, outputs, frames) = chromiums_window();
    let placed = call_result(&call, &chromium_walk(), &windows, &outputs, &frames, false);
    assert!(placed.matched);
    let mut resizing = chromium_walk();
    resizing.apps[0].nodes[3].extents = Some((15, 229, 1575, 966));
    let unsettled = call_result(&call, &resizing, &windows, &outputs, &frames, false);
    assert!(!unsettled.matched, "{}", unsettled.value);
    assert_eq!(unsettled.value["nodes"].as_array().map(Vec::len), Some(1));
    let windowless = call_result(&call, &chromium_walk(), &[], &outputs, &frames, false);
    assert!(!windowless.matched);
    // Not drawn: a window told visible and not yet in view, or one about to be arranged, may be
    // shown by a later walk; a window minimised, or on no output with nothing to arrange, not.
    let not_drawn = |change: &dyn Fn(&mut WindowDescription), arranging: bool| {
        let mut changed = windows.clone();
        changed[0].rect = None;
        change(&mut changed[0]);
        let found = call_result(
            &call,
            &chromium_walk(),
            &changed,
            &outputs,
            &frames,
            arranging,
        );
        (found.matched, found.value["nodes"][0]["no_rect"].clone())
    };
    assert_eq!(not_drawn(&|_| {}, false), (false, json!(NOT_SHOWN_YET)));
    let minimised = |window: &mut WindowDescription| window.minimised = true;
    assert_eq!(not_drawn(&minimised, false), (true, json!(MINIMISED)));
    let on_no_output = |window: &mut WindowDescription| window.output = None;
    assert_eq!(not_drawn(&on_no_output, false), (true, json!(HIDDEN)));
    assert_eq!(
        not_drawn(&on_no_output, true),
        (false, json!(NOT_SHOWN_YET))
    );

    // Extents asked and not answered, the walk cut first, may come; extents refused will not.
    let mut unanswered = chromium_walk();
    unanswered.apps[0].nodes[4].extents = None;
    let found = call_result(&call, &unanswered, &windows, &outputs, &frames, false);
    assert!(!found.matched);
    assert_eq!(
        found.value["nodes"][0]["no_rect"],
        json!(EXTENTS_UNANSWERED)
    );
    unanswered.apps[0].nodes[4].extents_refused = Some("org.a11y.Error: none".to_owned());
    let found = call_result(&call, &unanswered, &windows, &outputs, &frames, false);
    assert!(found.matched);
    assert_eq!(
        found.value["nodes"][0]["no_rect"],
        json!("no extents: its toolkit refused them: org.a11y.Error: none")
    );

    let mut root_only = chromium_walk();
    for node in &mut root_only.apps[0].nodes {
        node.candidate = false;
    }
    root_only.apps[0].nodes[0].candidate = true;
    let root = call_result(&call, &root_only, &windows, &outputs, &frames, false);
    assert!(root.matched, "{}", root.value);
    assert_eq!(
        root.value["nodes"][0]["no_rect"],
        json!(APPLICATION_ROOT),
        "{}",
        root.value
    );
}

/// A call whose wait ends between two walks answers what its last walk found, its reasons with
/// it, timed out; with no walk kept, nothing, timed out.
#[test]
fn a_wait_that_ends_answers_its_last_walk() {
    let registry = Registry::default();
    let (windows, outputs, frames) = chromiums_window();
    let mut resizing = chromium_walk();
    resizing.apps[0].nodes[3].extents = Some((15, 229, 1575, 966));
    let mut call = tree_call(1);
    call.last_found = Some(call_result(&call, &resizing, &windows, &outputs, &frames, false).value);
    let ended = result_json(timed_out_result(&mut call, &registry));
    assert_eq!(ended["timed_out"], json!(true), "{ended}");
    let reason = ended["nodes"][0]["no_rect"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with("units unknown: its web document"),
        "{ended}"
    );
    assert!(call.last_found.is_none());
    let nothing = result_json(timed_out_result(&mut call, &registry));
    assert_eq!(nothing["nodes"], json!([]), "{nothing}");
    assert_eq!(nothing["timed_out"], json!(true), "{nothing}");
}

/// The JSON a result gives in its text block.
fn result_json(result: ToolResult) -> Value {
    let body = result.into_result(Revision::Modern);
    let text = body["content"][0]["text"].as_str().expect("a text block");
    serde_json::from_str(text).expect("JSON")
}

/// A node its toolkit gives no area, AccessKit's (-1, -1, -1, -1) or an empty one, has no
/// rectangle and says so; no later walk would give it one, so it ends a wait.
#[test]
fn a_node_without_an_area_has_no_rectangle() {
    let call = tree_call(1);
    let (windows, outputs, frames) = chromiums_window();
    for extents in [(-1, -1, -1, -1), (315, 499, 0, 0)] {
        let mut walk = chromium_walk();
        walk.apps[0].nodes[4].extents = Some(extents);
        let found = call_result(&call, &walk, &windows, &outputs, &frames, false);
        let node = &found.value["nodes"][0];
        assert!(node["rect"].is_null(), "{node}");
        assert_eq!(node["no_rect"], json!(NO_EXTENTS), "{node}");
        assert!(found.matched);
    }
}

/// A call whose wait ends while a later walk is under way answers what its last whole walk
/// found, `timed_out` true, rather than the walk the wait's end cut.
#[test]
fn a_wait_that_ends_mid_walk_answers_the_last_whole_walk() {
    let mut bus = Bus::ready("wait-ends-mid-walk");
    let mut toolkit = embedded(&mut bus, &["/root/button"]);
    let call = AccessibilityCall {
        seat: bus.seat.0,
        window: None,
        pid: None,
        name: Some("press".to_owned()),
        role: None,
        states: Vec::new(),
        max_nodes: None,
        wait_ms: 1_500,
    };
    let refused = bus
        .accessibility
        .call(&json!(7), Revision::Modern, 0, call, &bus.compositor);
    assert!(refused.is_none(), "{refused:?}");
    // The first walk ends: its node has no window, so the call waits on, its result kept.
    bus.run_until("the first walk ends", &mut [&mut toolkit], |bus, _| {
        bus.accessibility
            .calls
            .first()
            .is_some_and(|call| call.last_found.is_some())
    });
    // The program stops answering: the next walk, 1 s later, is under way at the wait's end.
    toolkit.held = Some(Vec::new());
    bus.run_until("the call is answered", &mut [&mut toolkit], |bus, _| {
        !bus.answers.is_empty()
    });
    let answer = text_json(&bus.answers[0]);
    assert_eq!(answer["timed_out"], json!(true), "{answer}");
    assert_eq!(
        answer["nodes"].as_array().map(Vec::len),
        Some(1),
        "{answer}"
    );
    assert_eq!(answer["nodes"][0]["no_rect"], json!(NO_WINDOW), "{answer}");
}

/// A walk of a Chromium program Yuna woke less than 2 s ago says that its pages may not be there
/// yet; later, or of another toolkit, it says nothing.
#[test]
fn a_chromium_program_just_woken_is_noted() {
    let call = tree_call(1);
    let mut walk = chromium_walk();
    walk.apps[0].toolkit = Some(reader::CHROMIUM.to_owned());
    walk.apps[0].app.woken_at = Some(Instant::now());
    let found = call_result(&call, &walk, &[], &[], &[], false).value;
    let note = found["apps"][0]["note"].as_str().unwrap_or_default();
    assert!(
        note.starts_with("Yuna turned its web content on"),
        "{found}"
    );

    walk.apps[0].app.woken_at = Instant::now().checked_sub(WAKE_NOTE_FOR);
    let found = call_result(&call, &walk, &[], &[], &[], false).value;
    assert!(found["apps"][0].get("note").is_none(), "{found}");
    walk.apps[0].toolkit = Some("GTK".to_owned());
    walk.apps[0].app.woken_at = Some(Instant::now());
    let found = call_result(&call, &walk, &[], &[], &[], false).value;
    assert!(found["apps"][0].get("note").is_none(), "{found}");
}

/// Each application's root is asked its attributes once, at its embedding (ADR-0196): a program
/// that holds that call is asked no second one when it embeds again; once it answered, with an
/// error, it is not said woken, and a new embedding asks again.
#[test]
fn an_application_is_woken_once_at_its_embedding() {
    let mut bus = Bus::ready("wake");
    let mut toolkit = Program::connect(&mut bus, &["/root/button"]);
    toolkit.held = Some(Vec::new());
    let name = toolkit.name();
    let wakes = |program: &Program| {
        program.held.as_ref().map_or(0, |held| {
            held.iter()
                .filter(|call| {
                    call.member.as_deref() == Some("GetAttributes")
                        && call.path.as_deref() == Some("/root")
                })
                .count()
        })
    };
    let embed = toolkit.send(socket_call("Embed", &name, "/root"));
    bus.run_until("its root asked", &mut [&mut toolkit], |_, programs| {
        programs[0].reply(embed).is_some() && wakes(programs[0]) == 1
    });
    assert!(bus.apps()[0].woken_at.is_some());

    let unembed = toolkit.send(socket_call("Unembed", &name, "/root"));
    let again = toolkit.send(socket_call("Embed", &name, "/root"));
    bus.run_until("embedded again", &mut [&mut toolkit], |_, programs| {
        programs[0].reply(unembed).is_some() && programs[0].reply(again).is_some()
    });
    for _ in 0..10 {
        bus.round(&mut [&mut toolkit]);
    }
    assert_eq!(wakes(&toolkit), 1, "a second wake while the first waits");

    // The fake toolkit answers `GetAttributes` with an error: nothing was woken.
    toolkit.answer_again();
    bus.run_until("the wake answered", &mut [&mut toolkit], |bus, _| {
        bus.apps().first().is_some_and(|app| app.woken_at.is_none())
    });
    toolkit.held = Some(Vec::new());
    let unembed = toolkit.send(socket_call("Unembed", &name, "/root"));
    let third = toolkit.send(socket_call("Embed", &name, "/root"));
    bus.run_until("woken again", &mut [&mut toolkit], |_, programs| {
        programs[0].reply(unembed).is_some()
            && programs[0].reply(third).is_some()
            && wakes(programs[0]) == 1
    });
}
