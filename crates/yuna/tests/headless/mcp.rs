//! The MCP server in the test's own process (ADR-0033): requests written to its input, its
//! replies read from its output, each through a socket pair of its own, and the compositor's
//! windows opened by test clients of a seat. Its compositor is `yuna mcp`'s: no output, no socket
//! and no `wl_seat` for the owner's seat. `spawn` and the seats' sockets need a process that
//! reaps its children, so they are tested on the program, in `tests/mcp.rs`.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yuna::mcp::{
    MAX_CLIPBOARD_BYTES, MAX_LINE, MAX_OUTPUT_PIXELS, MAX_OUTPUT_SIDE, MAX_PROMISED,
    MAX_QUEUED_OUTPUT, MAX_TEXT_REPLY, MAX_WAITING_CALLS, MAX_WINDOWS_PER_PAGE, MAX_WORKSPACE_NAME,
    MODERN_REVISION, Server, Stop,
};
use yuna::{ClockMode, Compositor, Config, HeldFrames, OutputMode, RendererKind};
use yuna_colour::description::PG32UCDM;
use yuna_ipc::{Caller, Command};
use yuna_types::{OutputId, SeatId};

use crate::RED;
use crate::client::Client;
use crate::colour_client::{ColourClient, Primaries, RenderIntent, TransferFunction};
use crate::renderer::test_renderer;
use crate::selection_client::SelectionClient;

/// A test's end of a server: what it writes to, what it reads from.
pub struct Mcp {
    pub server: Server,
    requests: UnixStream,
    replies: UnixStream,
    read: Vec<u8>,
    next_id: u64,
}

impl Mcp {
    pub fn new(clock: ClockMode) -> Mcp {
        let compositor = Compositor::new(Config {
            outputs: Vec::new(),
            clock,
            listen: false,
            announce_owner_seat: false,
            ..crate::checked()
        })
        .expect("the compositor starts");
        Mcp::serving(compositor)
    }

    /// A server for `compositor`, a story's own: one with XWayland on, say.
    pub fn serving(compositor: Compositor) -> Mcp {
        let (input, requests) = UnixStream::pair().expect("a socket pair");
        let (output, replies) = UnixStream::pair().expect("a socket pair");
        replies.set_nonblocking(true).expect("non-blocking");
        let server = Server::new(
            compositor,
            OwnedFd::from(input),
            OwnedFd::from(output),
            None,
        )
        .expect("the server starts");
        Mcp {
            server,
            requests,
            replies,
            read: Vec::new(),
            next_id: 1,
        }
    }

    pub fn send(&mut self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.requests
            .write_all(line.as_bytes())
            .expect("the request is sent");
    }

    /// Sends a request on a thread of its own: one longer than the socket's buffer, which the
    /// story's thread, the server's too, would wait on for ever. Join it once it is answered.
    pub fn send_on_thread(&mut self, message: &Value) -> std::thread::JoinHandle<()> {
        let mut line = message.to_string();
        line.push('\n');
        let mut writer = self.requests.try_clone().expect("a second handle");
        std::thread::spawn(move || {
            writer
                .write_all(line.as_bytes())
                .expect("the request is sent");
        })
    }

    /// Lets the server run a round, then reads the replies that came.
    pub fn replies(&mut self) -> Vec<Value> {
        self.server
            .dispatch(Some(Duration::ZERO))
            .expect("the server dispatches");
        let mut buffer = [0; 65536];
        loop {
            match self.replies.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => self.read.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => panic!("the replies cannot be read: {error}"),
            }
        }
        let mut replies = Vec::new();
        while let Some(end) = self.read.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.read.drain(..=end).collect();
            replies.push(serde_json::from_slice(&line).expect("a reply is one JSON line"));
        }
        replies
    }

    /// Sends a request and waits, up to 5 s of real time, for its reply.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.reply_to(id)
    }

    pub fn reply_to(&mut self, id: u64) -> Value {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            if let Some(reply) = self.replies().into_iter().find(|r| r["id"] == json!(id)) {
                return reply;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no reply to request {id}");
    }

    /// Creates a seat with `seat create` and returns its handle.
    pub fn seat(&mut self) -> u64 {
        let created = self.call("seat", json!({"action": "create"}));
        assert_eq!(created["isError"], json!(false), "{created}");
        created["json"]["seat"].as_u64().expect("a handle")
    }

    /// Calls a tool in 2026-07-28 and returns its result, its JSON parsed under `json`.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.request(
            "tools/call",
            modern(json!({"name": tool, "arguments": arguments})),
        );
        crate::tool_result::with_json(reply["result"].clone())
    }
}

/// `params` with 2026-07-28's `_meta`.
pub fn modern(mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_REVISION,
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    params
}

/// Both revisions list the same tools; 2026-07-28 needs no earlier request, names its
/// revision and server in every result, and answers another revision with -32022; 2025-11-25
/// is served once a client opened with `initialize`.
#[test]
fn both_revisions_are_served_and_list_the_same_tools() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let modern_list = mcp.request("tools/list", modern(json!({})));
    assert_eq!(modern_list["result"]["resultType"], json!("complete"));
    assert_eq!(
        modern_list["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        json!("yuna")
    );
    let discover = mcp.request("server/discover", modern(json!({})));
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!([MODERN_REVISION])
    );
    let old = mcp.request(
        "tools/list",
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": "2025-03-26",
            "io.modelcontextprotocol/clientCapabilities": {}
        }}),
    );
    assert_eq!(old["error"]["code"], json!(-32022));
    assert_eq!(old["error"]["data"]["supported"], json!([MODERN_REVISION]));
    let before_initialize = mcp.request("tools/list", json!({}));
    assert_eq!(before_initialize["error"]["code"], json!(-32602));

    let initialize = mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {},
               "clientInfo": {"name": "test", "version": "1"}}),
    );
    assert_eq!(initialize["result"]["protocolVersion"], json!("2025-11-25"));
    mcp.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let legacy_list = mcp.request("tools/list", json!({}));
    assert_eq!(legacy_list["result"].get("resultType"), None);
    assert_eq!(
        legacy_list["result"]["tools"],
        modern_list["result"]["tools"]
    );
    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
    let unknown = mcp.request("tools/call", json!({"name": "teleport"}));
    assert_eq!(unknown["error"]["code"], json!(-32602));

    // A line that is not JSON, or JSON that is no request, is answered without an id, and the
    // server goes on.
    mcp.requests
        .write_all(b"{not json\n")
        .expect("the line is sent");
    mcp.send(&json!("not a request"));
    let replies = mcp.replies();
    assert_eq!(replies[0]["error"]["code"], json!(-32700));
    assert_eq!(replies[1]["error"]["code"], json!(-32600));
    assert!(replies.iter().all(|reply| reply["id"] == Value::Null));
    assert_eq!(mcp.server.stopping(), None);
}

/// `outputs` creates, lists and removes a seat's outputs; bad modes, the seat's last output and
/// a call without its seat are refused as tool errors, which the model reads.
#[test]
fn outputs_are_created_listed_and_removed() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let no_seat = mcp.call("outputs", json!({"action": "list"}));
    assert_eq!(no_seat["isError"], json!(true));
    let unknown_seat = mcp.call("outputs", json!({"action": "list", "seat": 2}));
    assert_eq!(unknown_seat["isError"], json!(true));
    let text = unknown_seat["content"][0]["text"]
        .as_str()
        .expect("a reason");
    assert!(text.contains("seat create"), "{text}");
    let seat = mcp.seat();
    assert_eq!(seat, 2);
    let created = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 1920, "height": 1080, "rate": 60,
               "scale": 1}),
    );
    assert_eq!(created["isError"], json!(false));
    let output = &created["json"]["output"];
    assert_eq!(output["id"], json!(2));
    assert_eq!(output["seat"], json!(2));
    assert_eq!(output["name"], json!("HEADLESS-2"));
    assert_eq!(output["refresh_mhz"], json!(60_000));
    assert_eq!(
        output["logical"],
        json!({"x": 2560.0, "y": 0.0, "width": 1920.0, "height": 1080.0})
    );
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    let ids: Vec<&Value> = listed["json"]["outputs"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|output| &output["id"])
        .collect();
    assert_eq!(ids, [&json!(1), &json!(2)]);

    let bad = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "rate": 5000}),
    );
    assert_eq!(bad["isError"], json!(true));
    let unknown_field = mcp.call(
        "outputs",
        json!({"action": "list", "seat": seat, "verbose": true}),
    );
    assert_eq!(unknown_field["isError"], json!(true));

    let removed = mcp.call(
        "outputs",
        json!({"action": "remove", "seat": seat, "output": 1}),
    );
    assert_eq!(removed["json"], json!({"removed": 1}));
    let last = mcp.call(
        "outputs",
        json!({"action": "remove", "seat": seat, "output": 2}),
    );
    assert_eq!(last["isError"], json!(true));
    assert_eq!(mcp.server.compositor().outputs().len(), 1);
}

/// A seat's output may run under VRR and announce the owner's monitor's HDR colours, which
/// `outputs list` tells; a range less than twice as wide as its least rate is refused. `windows`
/// gives the colours a window's surfaces declared only when asked, when it answers at once and
/// when it answers a waiting call (ADR-0049).
#[test]
fn vrr_and_hdr_outputs_are_listed_and_declared_colours_given_when_asked() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let narrow = mcp.call(
        "seat",
        json!({"action": "create", "rate": 240, "vrr_min": 200}),
    );
    assert_eq!(narrow["isError"], json!(true));
    let text = narrow["content"][0]["text"].as_str().expect("a reason");
    assert!(text.contains("VRR range of 200 to 240 Hz"), "{text}");
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 1920, "height": 1080, "rate": 240, "scale": 1,
               "vrr_min": 48, "hdr": true}),
    );
    assert_eq!(created["isError"], json!(false), "{created}");
    let seat = created["json"]["seat"].as_u64().expect("a handle");
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    let output = &listed["json"]["outputs"][0];
    assert_eq!(output["refresh_mhz"], json!(240_000));
    assert_eq!(output["vrr"], json!({"min": 48.0, "max": 240.0}));
    assert_eq!(output["hdr"], json!("PG32UCDM"));

    let narrow = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "rate": 240, "vrr_min": 200}),
    );
    assert_eq!(narrow["isError"], json!(true));
    let text = narrow["content"][0]["text"].as_str().expect("a reason");
    assert!(text.contains("VRR range of 200 to 240 Hz"), "{text}");
    let plain = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 640, "height": 480, "rate": 60,
               "scale": 1}),
    );
    assert_eq!(plain["json"]["output"]["vrr"], Value::Null);
    assert_eq!(plain["json"]["output"]["hdr"], Value::Null);

    // A call that waits for the window, asking for its colours.
    mcp.send(&json!({"jsonrpc": "2.0", "id": 300, "method": "tools/call",
                      "params": modern(json!({"name": "windows", "arguments": {
                          "seat": seat, "app_id": "org.example.Hdr", "colour": true,
                          "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    // A window whose first buffer comes with PQ over BT.2020, the least an HDR10 client sends.
    let mut colour = ColourClient::connect(mcp.server.compositor(), SeatId(seat), 3);
    let params = colour.params();
    params.set_tf_named(TransferFunction::St2084Pq);
    params.set_primaries_named(Primaries::Bt2020);
    let description = colour.create(params);
    colour.roundtrip(mcp.server.compositor());
    assert!(colour.events(description).ready.is_some());
    let window = colour.client.open_window(mcp.server.compositor());
    colour
        .client
        .set_app_id_and_title(window, "org.example.Hdr", "HDR");
    colour.client.ack(window);
    let surface = colour.client.window(window).surface.clone();
    colour
        .colour_surface(&surface)
        .set_image_description(colour.description(description), RenderIntent::Perceptual);
    colour.client.attach(window, 400, 300, RED);
    colour.client.commit(window);
    colour.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());

    let bt2020 = json!({
        "red": [0.708, 0.292], "green": [0.17, 0.797], "blue": [0.131, 0.046],
        "white": [0.3127, 0.329],
    });
    // PQ's luminances when a client sets none: 0.005, 10,000 and 203 cd/m²; its target, the
    // same volume.
    let declared = json!([{
        "role": "window",
        "transfer_function": "st2084_pq",
        "primaries": "bt2020",
        "luminances": {"min": 0.005, "max": 10_000, "reference": 203},
        "target_primaries": bt2020,
        "target_luminance": {"min": 0.005, "max": 10_000},
        "max_cll": null,
        "max_fall": null,
        "intent": "perceptual",
    }]);
    let waited = mcp.reply_to(300);
    let windows = &crate::tool_result::result_json(&waited["result"])["windows"].clone();
    assert_eq!(windows[0]["app_id"], json!("org.example.Hdr"));
    assert_eq!(windows[0]["colours"], declared);

    let asked = mcp.call("windows", json!({"seat": seat, "colour": true}));
    let with_colours = &asked["json"]["windows"][0];
    assert_eq!(with_colours["colours"], declared);
    for arguments in [
        json!({"seat": seat}),
        json!({"seat": seat, "colour": false}),
    ] {
        let listed = mcp.call("windows", arguments);
        let window = &listed["json"]["windows"][0];
        assert_eq!(window.get("colours"), None, "{listed}");
        // Nothing else differs.
        let mut without = with_colours.clone();
        without
            .as_object_mut()
            .expect("an object")
            .remove("colours");
        assert_eq!(window, &without);
    }
    // A window that declared nothing gives an empty list.
    let mut other = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let undeclared = other.open_window(mcp.server.compositor());
    other.ack(undeclared);
    other.attach(undeclared, 400, 300, RED);
    other.commit(undeclared);
    other.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());
    let asked = mcp.call("windows", json!({"seat": seat, "colour": true}));
    let windows = &asked["json"]["windows"];
    assert_eq!(windows[0]["colours"], declared);
    assert_eq!(windows[1]["colours"], json!([]));
}

/// `yuna mcp --output`'s VRR range and HDR monitor reach each new seat's output, as its size
/// does; a call's own values replace them.
#[test]
fn the_seats_default_output_gives_its_vrr_range_and_hdr_monitor() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let default = OutputMode::new(1920, 1080, 240.0, 1.0)
        .and_then(|mode| mode.with_vrr(48.0))
        .expect("a mode")
        .with_hdr(PG32UCDM);
    mcp.server.set_seat_output(default);
    let seat = mcp.seat();
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    let output = &listed["json"]["outputs"][0];
    assert_eq!(output["width"], json!(1920));
    assert_eq!(output["vrr"], json!({"min": 48.0, "max": 240.0}));
    assert_eq!(output["hdr"], json!("PG32UCDM"));

    let own = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "vrr_min": 60, "hdr": false}),
    );
    let output = &own["json"]["output"];
    assert_eq!(output["vrr"], json!({"min": 60.0, "max": 240.0}), "{own}");
    assert_eq!(output["hdr"], Value::Null);
    // A call that names its own rate gets no default range: a fixed 60 Hz, though 48 Hz is
    // more than half of 60.
    let slow = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "rate": 60}),
    );
    let output = &slow["json"]["output"];
    assert_eq!(output["vrr"], Value::Null, "{slow}");
    assert_eq!(output["refresh_mhz"], json!(60_000));
}

/// `windows` waits for a window that matches, and is answered as soon as one maps; a waiting
/// call that is cancelled is never answered; one whose time is up is answered with no window.
#[test]
fn windows_waits_for_a_window_until_it_maps_its_time_is_up_or_it_is_cancelled() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let empty = mcp.call("windows", json!({"seat": seat}));
    assert_eq!(empty["json"], json!({"windows": []}));
    let waits = [
        (
            100,
            json!({"seat": seat, "app_id": "org.example.Test", "wait_ms": 10_000}),
        ),
        (101, json!({"seat": seat, "wait_ms": 10_000})),
        (
            102,
            json!({"seat": seat, "app_id": "org.example.Other", "wait_ms": 30}),
        ),
    ];
    for (id, arguments) in &waits {
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                          "params": modern(json!({"name": "windows", "arguments": arguments}))}));
    }
    mcp.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": {"requestId": 101, "reason": "the test"}}),
    );
    assert_eq!(mcp.replies(), Vec::<Value>::new());

    let timed_out = mcp.reply_to(102);
    assert_eq!(
        crate::tool_result::result_json(&timed_out["result"]),
        json!({"windows": [], "timed_out": true})
    );

    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = client.create_window();
    client.set_app_id_and_title(window, "org.example.Test", "Test");
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    // Mapped, not yet placed: the call waits for the refresh that arranges the layout, which
    // the manual clock reaches only when moved.
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    crate::run_armed_deadlines(mcp.server.compositor());
    let found = mcp.reply_to(100);
    let windows = &crate::tool_result::result_json(&found["result"])["windows"].clone();
    assert_eq!(windows[0]["app_id"], json!("org.example.Test"));
    assert_eq!(windows[0]["seat"], json!(seat));
    assert_eq!(windows[0]["title"], json!("Test"));
    assert_eq!(windows[0]["output"], json!(1));
    assert_eq!(
        windows[0]["rect"],
        json!({"x": 16.0, "y": 16.0, "width": 1256.0, "height": 1408.0})
    );
    // The cancelled call stays unanswered.
    std::thread::sleep(Duration::from_millis(20));
    assert!(mcp.replies().iter().all(|reply| reply["id"] != json!(101)));

    let too_long = mcp.call("windows", json!({"seat": seat, "wait_ms": 60_000}));
    assert_eq!(too_long["isError"], json!(true));
}

/// A `tools/call` of `name` with `arguments`, request `id`, in 2026-07-28.
fn tool_request(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
           "params": modern(json!({"name": name, "arguments": arguments}))})
}

/// `notifications/cancelled` of request `id`.
fn cancellation(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
           "params": {"requestId": id, "reason": "the test"}})
}

/// The text of a failure's result, which must be one.
fn failure_text(reply: &Value) -> String {
    assert_eq!(reply["result"]["isError"], json!(true), "{reply:.300}");
    reply["result"]["content"][0]["text"]
        .as_str()
        .expect("a reason")
        .to_owned()
}

/// What the calls that wait reserve for their answers takes 32 MiB at most (ADR-0179): `rest`
/// waits, which reserve 1 MiB each with their envelope and id, are taken while they fit, and the
/// next, of any tool, is refused at once, saying what is reserved and by what; a call that ends
/// gives its reservation back. A seat's closing is never refused, those waits, of every seat, not
/// ended by it, filling the bound. At most 64 calls wait, too, when they reserve less
/// (`selection_mcp.rs`).
#[test]
fn waits_are_refused_past_32_mib_reserved_and_a_seats_closing_never() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let ids: Vec<u64> = (500..500 + MAX_WAITING_CALLS as u64).collect();
    for &id in &ids {
        mcp.send(&tool_request(id, "rest", json!({"wait_ms": 10_000})));
    }
    let refused = mcp.replies();
    let waiting = ids.len() - refused.len();
    // 32 MiB holds 31 of 1 MiB and some 200 bytes each.
    assert_eq!(waiting, 31, "{:.300}", refused[0]);
    let promised = mcp.server.promised();
    assert!(promised <= MAX_PROMISED, "{promised}");
    assert!(promised + MAX_TEXT_REPLY > MAX_PROMISED, "{promised}");
    let reason = format!(
        "{promised} are taken, {promised} by {waiting} calls that wait and 0 by 0 answers not \
         read yet"
    );
    for (reply, id) in refused.iter().zip(&ids[waiting..]) {
        assert_eq!(reply["id"], json!(id));
        let text = failure_text(reply);
        assert!(
            text.contains(&format!("past the {MAX_PROMISED} ")),
            "{text}"
        );
        assert!(text.contains(&reason), "{text}");
    }
    let windows = json!({"seat": seat, "app_id": "none", "wait_ms": 10_000});
    mcp.send(&tool_request(600, "windows", windows.clone()));
    assert!(failure_text(&mcp.reply_to(600)).contains(&reason));

    // A call cancelled gives its reservation back: another takes it.
    mcp.send(&cancellation(500));
    mcp.send(&tool_request(601, "windows", windows));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    assert_eq!(mcp.server.promised(), promised);

    // The seat closes while the bound is full: its window's wait fails, the `rest` waits go on.
    // Ids of three digits each: each reserves the same.
    assert_eq!(promised % waiting, 0);
    let still = promised - promised / waiting;
    mcp.send(&tool_request(
        602,
        "seat",
        json!({"action": "close", "seat": seat}),
    ));
    let replies = replies_until(&mut mcp, 602);
    let ids_told: Vec<&Value> = replies.iter().map(|reply| &reply["id"]).collect();
    assert_eq!(ids_told, [&json!(601), &json!(602)], "the wait fails first");
    let closed = crate::tool_result::with_json(replies[1]["result"].clone());
    assert_eq!(closed["isError"], json!(false), "{closed}");
    assert_eq!(closed["json"]["closed"], json!(seat));
    let failed = failure_text(&replies[0]);
    assert!(failed.contains("was closed"), "{failed}");
    assert_eq!(mcp.server.promised(), still);
    for &id in &ids[1..waiting] {
        mcp.send(&cancellation(id));
    }
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    assert_eq!(mcp.server.promised(), 0);
}

/// A step of [`calls_ended_by_any_path_give_back_what_they_reserved`].
#[derive(Debug, Clone)]
enum CallStep {
    /// A `windows` call that waits, for the windows `Open` makes or for none; short, its time
    /// up at the next `Pause`, or long.
    Windows { matching: bool, short: bool },
    /// An `events` call that waits for a window's opening.
    Events { short: bool },
    /// A `rest` call that counts, of the seat or of every seat.
    Rest { of_seat: bool, short: bool },
    /// 16 long `rest` calls of every seat at once, which near the bound.
    Burst,
    /// A `capture` of the seat's output.
    Capture,
    /// A `clipboard get` of the seat's clipboard, of one byte or of 1 MiB, which waits for the
    /// program that copied until `Answer`.
    Clipboard { large: bool },
    /// The program that copied writes into every pipe it was sent since, and closes it.
    Answer,
    /// A call refused at its start: a wait past `MAX_WAIT`.
    Refused,
    /// The cancellation of a call sent, the newest but `n`.
    Cancel(usize),
    /// A window opens, which the waits for one match, and is placed.
    Open,
    /// The clock runs its deadlines: captures' frames, windows' places.
    Advance,
    /// The seat closes, failing its calls, and another is made.
    Close,
    /// 30 ms of real time pass: the short calls' time is up.
    Pause,
}

fn call_step() -> impl proptest::strategy::Strategy<Value = CallStep> {
    use proptest::prelude::*;
    prop_oneof![
        3 => (any::<bool>(), any::<bool>())
            .prop_map(|(matching, short)| CallStep::Windows { matching, short }),
        2 => any::<bool>().prop_map(|short| CallStep::Events { short }),
        2 => (any::<bool>(), any::<bool>())
            .prop_map(|(of_seat, short)| CallStep::Rest { of_seat, short }),
        1 => Just(CallStep::Burst),
        1 => Just(CallStep::Capture),
        2 => any::<bool>().prop_map(|large| CallStep::Clipboard { large }),
        1 => Just(CallStep::Answer),
        1 => Just(CallStep::Refused),
        2 => (0..8_usize).prop_map(CallStep::Cancel),
        1 => Just(CallStep::Open),
        1 => Just(CallStep::Advance),
        1 => Just(CallStep::Close),
        1 => Just(CallStep::Pause),
    ]
}

/// A small seat, light to capture; its handle.
fn small_seat(mcp: &mut Mcp) -> u64 {
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 320, "height": 240, "rate": 60, "scale": 1}),
    );
    created["json"]["seat"]
        .as_u64()
        .unwrap_or_else(|| panic!("{created}"))
}

/// A program of `seat` that copied text to its clipboard, and its source: it writes what it is
/// asked only when a story says so, so that a `clipboard get` of the seat waits for it.
fn start_copier(mcp: &mut Mcp, seat: u64) -> (SelectionClient, usize) {
    let mut copier = crate::selection_mcp::focused_client(mcp, seat);
    let source = copier.set_clipboard(&["text/plain;charset=utf-8"], copier.enter_serial());
    copier.roundtrip(mcp.server.compositor());
    (copier, source)
}

/// Random sequences of calls that wait, started, answered by a window, a frame or the program
/// that copied, timed out, cancelled, refused at their start by their arguments or by a bound,
/// and failed by their seat's closing: what Yuna holds for its client, summed over the calls'
/// records, never passes 32 MiB, and comes back to 0 once every call has ended (ADR-0179). A call
/// refused leaves nothing; one ended by any path gives its reservation back with its record. A
/// seat's closing here waits for nothing, since `spawn` needs a process that reaps its children:
/// `tests/mcp.rs` shows one that waits counted and given back.
#[test]
fn calls_ended_by_any_path_give_back_what_they_reserved() {
    use proptest::test_runner::{Config as RunnerConfig, TestRunner};
    let mut runner = TestRunner::new(RunnerConfig {
        // `PROPTEST_CASES=<n>` runs more, as in `random_requests.rs`.
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|cases| cases.parse().ok())
            .unwrap_or(12),
        failure_persistence: None,
        ..RunnerConfig::default()
    });
    runner
        .run(&proptest::collection::vec(call_step(), 1..60), |steps| {
            let by_count = format!("{MAX_WAITING_CALLS} calls wait already");
            let mut mcp = Mcp::new(ClockMode::Manual);
            let mut seat = small_seat(&mut mcp);
            let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
            let (mut copier, mut source) = start_copier(&mut mcp, seat);
            let mut sent: Vec<u64> = Vec::new();
            let mut most = 0;
            for step in &steps {
                let id = 10_000 + sent.len() as u64;
                let wait_ms = |short: bool| if short { 20 } else { 40_000 };
                let call = match step {
                    CallStep::Windows { matching, short } => {
                        let app_id = if *matching { "org.example.Seq" } else { "none" };
                        Some((
                            "windows",
                            json!({"seat": seat, "app_id": app_id,
                                                "wait_ms": wait_ms(*short)}),
                        ))
                    }
                    CallStep::Events { short } => Some((
                        "events",
                        json!({"seat": seat,
                        "kinds": ["window_opened"], "wait_ms": wait_ms(*short)}),
                    )),
                    CallStep::Rest { of_seat, short } => {
                        let mut arguments = json!({"wait_ms": wait_ms(*short)});
                        if *of_seat {
                            arguments["seat"] = json!(seat);
                        }
                        Some(("rest", arguments))
                    }
                    CallStep::Capture => Some(("capture", json!({"seat": seat}))),
                    CallStep::Clipboard { large } => {
                        let max_bytes = if *large { MAX_CLIPBOARD_BYTES } else { 1 };
                        Some((
                            "clipboard",
                            json!({"action": "get", "seat": seat, "max_bytes": max_bytes}),
                        ))
                    }
                    CallStep::Refused => {
                        Some(("windows", json!({"seat": seat, "wait_ms": 60_000})))
                    }
                    _ => None,
                };
                if let Some((name, arguments)) = call {
                    mcp.send(&tool_request(id, name, arguments));
                    sent.push(id);
                }
                match step {
                    CallStep::Burst => {
                        for n in 0..16 {
                            let id = id + n;
                            mcp.send(&tool_request(id, "rest", json!({"wait_ms": 40_000})));
                            sent.push(id);
                        }
                    }
                    CallStep::Cancel(newest_but) if !sent.is_empty() => {
                        let index = sent.len() - 1 - newest_but % sent.len();
                        mcp.send(&cancellation(sent[index]));
                    }
                    CallStep::Open => {
                        open_placed_window(&mut mcp, &mut client, "org.example.Seq", "seq");
                    }
                    CallStep::Advance => crate::run_armed_deadlines(mcp.server.compositor()),
                    CallStep::Answer => {
                        copier.roundtrip(mcp.server.compositor());
                        for pipe in copier.take_sent(source) {
                            // A read cancelled has closed its end: the write fails, as it may.
                            let _ = std::fs::File::from(pipe).write_all(b"copied");
                        }
                    }
                    CallStep::Close => {
                        let closed = mcp.call("seat", json!({"action": "close", "seat": seat}));
                        assert_eq!(closed["isError"], json!(false), "{closed}");
                        seat = small_seat(&mut mcp);
                        client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
                        (copier, source) = start_copier(&mut mcp, seat);
                    }
                    CallStep::Pause => std::thread::sleep(Duration::from_millis(30)),
                    _ => {}
                }
                let replies = mcp.replies();
                // A get waits for the program that copied, unless a bound refuses it.
                if matches!(step, CallStep::Clipboard { .. })
                    && let Some(reply) = replies.iter().find(|reply| reply["id"] == json!(id))
                {
                    let reason = failure_text(reply);
                    assert!(
                        reason.contains("calls that wait") || reason == by_count,
                        "{reason}"
                    );
                }
                let promised = mcp.server.promised();
                assert!(promised <= MAX_PROMISED, "{promised} after {step:?}");
                most = most.max(promised);
            }
            // Two bursts more fill it whatever came before: those past it are refused at once,
            // by the bytes reserved, or by the count when most calls waiting reserve little.
            let first = 10_000 + sent.len() as u64;
            for id in first..first + 32 {
                mcp.send(&tool_request(id, "rest", json!({"wait_ms": 40_000})));
                sent.push(id);
            }
            let refused: Vec<Value> = mcp
                .replies()
                .into_iter()
                .filter(|reply| reply["id"].as_u64() >= Some(first))
                .collect();
            assert!(!refused.is_empty());
            for reply in &refused {
                let reason = failure_text(reply);
                assert!(
                    reason.contains("calls that wait") || reason == by_count,
                    "{reply:.300}"
                );
            }
            assert!(mcp.server.promised() <= MAX_PROMISED);
            // Every call ends: the seat's with it, every one cancelled.
            let closed = mcp.call("seat", json!({"action": "close", "seat": seat}));
            assert_eq!(closed["isError"], json!(false), "{closed}");
            for &id in &sent {
                mcp.send(&cancellation(id));
            }
            mcp.replies();
            assert_eq!(mcp.server.promised(), 0, "{most} at most, after {steps:?}");
            Ok(())
        })
        .expect("what is reserved stays within its bound, and is given back");
}

/// A manual clock moves through `clock`, running the frames due on the way, never past real
/// time; a real clock refuses to be moved.
#[test]
fn the_clock_steps_only_a_manual_clock_and_never_past_real_time() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let now = mcp.call("clock", json!({"action": "now"}))["json"].clone();
    assert_eq!(now["mode"], json!("manual"));
    let start = now["now_ns"].as_u64().expect("a time");
    assert!(now["real_now_ns"].as_u64().expect("a time") >= start);
    let ahead = mcp.call("clock", json!({"action": "advance", "by_ms": 3_600_000}));
    assert_eq!(ahead["isError"], json!(true));
    let text = ahead["content"][0]["text"].as_str().expect("a reason");
    assert!(text.contains("never runs ahead of real time"), "{text}");
    std::thread::sleep(Duration::from_millis(5));
    let stepped = mcp.call("clock", json!({"action": "advance", "by_ns": 2_000_000}));
    assert_eq!(stepped["isError"], json!(false));
    assert_eq!(stepped["json"]["now_ns"].as_u64(), Some(start + 2_000_000));
    let neither = mcp.call("clock", json!({"action": "advance"}));
    assert_eq!(neither["isError"], json!(true));

    let mut real = Mcp::new(ClockMode::Real);
    let refused = real.call("clock", json!({"action": "advance", "by_ns": 1}));
    assert_eq!(refused["isError"], json!(true));
    assert_eq!(
        real.call("clock", json!({"action": "now"}))["json"]["mode"],
        json!("real")
    );
}

/// `clock` says `drawing` while a frame given to the GPU has not ended, and nothing of it otherwise.
#[test]
fn the_clock_says_that_a_frame_is_being_drawn() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    mcp.server.compositor().hold_frames(HeldFrames::InFlight);
    mcp.call("seat", json!({"action": "create"}));
    // Past the refresh of the seat's output.
    std::thread::sleep(Duration::from_millis(40));
    let drawing = mcp.call("clock", json!({"action": "advance", "by_ms": 40}));
    let given = test_renderer() == RendererKind::Vulkan;
    assert_eq!(
        drawing["json"].get("drawing"),
        given.then_some(&json!(true)),
        "{drawing}"
    );
    mcp.server.compositor().hold_frames(HeldFrames::Free);
    let ended = mcp.call("clock", json!({"action": "now"}));
    assert_eq!(ended["json"].get("drawing"), None, "{ended}");
}

/// A server that cannot reap children starts no program, and says so.
#[test]
fn spawn_is_refused_without_a_reaper() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let refused = mcp.call("spawn", json!({"action": "start", "command": ["true"]}));
    assert_eq!(refused["isError"], json!(true));
}

/// While a client does not read its replies, the server stops reading its requests once
/// 16 MiB of replies wait, and reads them again once the client has read; every reply comes,
/// in order.
#[test]
fn a_client_that_does_not_read_its_replies_stops_being_read() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let request = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list",
                         "params": modern(json!({}))});
    let reply_length = {
        let reply = mcp.request("tools/list", modern(json!({})));
        reply.to_string().len() + 1
    };
    let count = MAX_QUEUED_OUTPUT / reply_length * 2;
    let mut writer = mcp.requests.try_clone().expect("a second handle");
    let lines: String = (0..count)
        .map(|index| {
            let mut request = request.clone();
            request["id"] = json!(index + 1_000);
            request.to_string() + "\n"
        })
        .collect();
    let writing = std::thread::spawn(move || writer.write_all(lines.as_bytes()));
    let until = Instant::now() + Duration::from_secs(20);
    while !mcp.server.input_paused() {
        assert!(Instant::now() < until, "the input was never paused");
        mcp.server
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the server dispatches");
    }
    // Each request is answered only while fewer than 16 MiB wait: the bound passes by one reply
    // at most.
    let queued = mcp.server.queued_output();
    assert!(queued >= MAX_QUEUED_OUTPUT, "{queued}");
    assert!(queued < MAX_QUEUED_OUTPUT + reply_length, "{queued}");
    // Paused, it reads nothing more: what waits does not grow.
    for _ in 0..10 {
        mcp.server
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the server dispatches");
    }
    assert_eq!(mcp.server.queued_output(), queued);

    let mut ids = Vec::new();
    while ids.len() < count {
        assert!(Instant::now() < until, "{} replies of {count}", ids.len());
        ids.extend(
            mcp.replies()
                .iter()
                .filter_map(|reply| reply["id"].as_u64()),
        );
    }
    assert_eq!(ids, (1_000..1_000 + count as u64).collect::<Vec<_>>());
    writing
        .join()
        .expect("the writer")
        .expect("every request was written");
    assert!(!mcp.server.input_paused());
}

/// A line longer than 1 MiB ends the connection.
#[test]
fn a_line_over_a_mebibyte_ends_the_connection() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let mut writer = mcp.requests.try_clone().expect("a second handle");
    let writing = std::thread::spawn(move || {
        // The server stops reading partway: the rest of the write may fail.
        let _ = writer.write_all(&vec![b' '; MAX_LINE + 2]);
    });
    let until = Instant::now() + Duration::from_secs(10);
    while mcp.server.stopping().is_none() {
        assert!(Instant::now() < until, "the line was never refused");
        mcp.server
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the server dispatches");
    }
    assert!(matches!(mcp.server.stopping(), Some(Stop::Broken(_))));
    drop(mcp);
    writing.join().expect("the writer");
}

/// A client that closes its input stops the server, which still writes the replies it owes.
#[test]
fn closing_the_input_stops_the_server_after_its_last_replies() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    mcp.send(&json!({"jsonrpc": "2.0", "id": 9, "method": "tools/list",
                      "params": modern(json!({}))}));
    mcp.requests
        .shutdown(std::net::Shutdown::Write)
        .expect("the input closes");
    let until = Instant::now() + Duration::from_secs(5);
    let mut replies = Vec::new();
    while mcp.server.stopping().is_none() {
        assert!(Instant::now() < until, "the server never stopped");
        replies.extend(mcp.replies());
    }
    assert_eq!(mcp.server.stopping(), Some(&Stop::InputClosed));
    replies.extend(mcp.replies());
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], json!(9));
    let Mcp { server, .. } = mcp;
    assert_eq!(server.finish(), Stop::InputClosed);
}

/// Two seats through MCP alone, on a real clock: each lists its own outputs and windows, an id
/// of the other's is unknown, the pointer and the keyboard reach a seat's own client, a window
/// moves to a workspace, and a closed seat's handle fails plainly. A manual-clock Yuna holds one
/// seat.
#[test]
fn seats_through_mcp_keep_to_their_own() {
    let mut manual = Mcp::new(ClockMode::Manual);
    manual.seat();
    let second = manual.call("seat", json!({"action": "create"}));
    assert_eq!(second["isError"], json!(true));

    let mut mcp = Mcp::new(ClockMode::Real);
    let a = mcp.seat();
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 1280, "height": 720, "rate": 60, "scale": 1}),
    );
    let b = created["json"]["seat"].as_u64().expect("a handle");
    assert_eq!((a, b), (2, 3));
    assert_eq!(
        created["json"]["socket"],
        Value::Null,
        "no reaper, no socket"
    );
    let output_b = created["json"]["outputs"][0]["id"].clone();
    assert_eq!(
        created["json"]["outputs"][0]["logical"],
        json!({"x": 2560.0, "y": 0.0, "width": 1280.0, "height": 720.0})
    );
    let listed = mcp.call("seat", json!({"action": "list"}));
    assert_eq!(listed["json"]["seats"].as_array().map(Vec::len), Some(2));
    let outputs_a = mcp.call("outputs", json!({"action": "list", "seat": a}));
    assert_eq!(
        outputs_a["json"]["outputs"].as_array().map(Vec::len),
        Some(1)
    );
    let theirs = mcp.call(
        "outputs",
        json!({"action": "remove", "seat": a, "output": output_b}),
    );
    assert_eq!(theirs["isError"], json!(true));
    assert!(mcp.call("pointer", json!({"action": "get", "seat": 1}))["isError"] == json!(true));

    let mut client =
        crate::input_client::InputClient::connect(mcp.server.compositor(), SeatId(a), "agent-2");
    let window = client.client.create_window();
    client.client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.client.ack(window);
    client.client.attach(window, 400, 300, RED);
    client.client.commit(window);
    client.roundtrip(mcp.server.compositor());
    let found = mcp.call("windows", json!({"seat": a, "wait_ms": 5_000}));
    let id = found["json"]["windows"][0]["id"].clone();
    assert_eq!(found["json"]["windows"][0]["seat"], json!(a));
    let none = mcp.call("windows", json!({"seat": b}));
    assert_eq!(none["json"]["windows"], json!([]));

    let clicked = mcp.call(
        "pointer",
        json!({"action": "click", "seat": a, "x": 26, "y": 26}),
    );
    let pointer = &clicked["json"]["pointer"];
    assert_eq!(pointer["window"], id, "{clicked}");
    assert_eq!(pointer["output"], json!(1));
    assert_eq!(pointer["surface_position"], json!({"x": 10.0, "y": 10.0}));
    assert_eq!(pointer["buttons"], json!([]));
    let half = mcp.call("pointer", json!({"action": "click", "seat": a, "x": 26}));
    assert_eq!(half["isError"], json!(true));
    let typed = mcp.call(
        "keyboard",
        json!({"action": "type", "seat": a, "text": "hé"}),
    );
    assert_eq!(typed["json"]["keyboard_window"], id, "{typed}");
    client.roundtrip(mcp.server.compositor());
    assert_eq!(client.state.typed, "hé");
    let on_b = mcp.call("keyboard", json!({"action": "tap", "seat": b, "keys": "a"}));
    assert_eq!(on_b["json"]["keyboard_window"], Value::Null);
    client.roundtrip(mcp.server.compositor());
    assert_eq!(client.state.typed, "hé");
    assert_eq!(typed["json"]["text_field"], json!(false));
    let refused = mcp.call(
        "keyboard",
        json!({"action": "preedit", "seat": a, "text": "にほ"}),
    );
    assert_eq!(refused["isError"], json!(true), "no field enabled");

    // Its text field enabled, text composed shows, and a character outside `us` is committed.
    client.enable_text_field(true);
    client.roundtrip(mcp.server.compositor());
    let read = mcp.call("keyboard", json!({"action": "get", "seat": a}));
    let call = read["json"]["call"].clone();
    assert!(call.is_u64(), "{read}");
    assert_eq!(
        read["json"],
        json!({"keyboard_window": id, "text_field": true, "layout": "us", "variant": "", "options": "",
            "call": call})
    );
    let composed = mcp.call(
        "keyboard",
        json!({"action": "preedit", "seat": a, "text": "にほ"}),
    );
    assert_eq!(composed["isError"], json!(false), "{composed}");
    client.roundtrip(mcp.server.compositor());
    assert_eq!(client.state.preedit.as_deref(), Some("にほ"));
    mcp.call(
        "keyboard",
        json!({"action": "type", "seat": a, "text": "日本"}),
    );
    client.roundtrip(mcp.server.compositor());
    assert_eq!(client.state.preedit, None);
    assert_eq!(client.state.received, "hé日本");

    let moved = mcp.call(
        "workspaces",
        json!({"action": "move_window", "seat": a, "window": id, "workspace": "web"}),
    );
    let workspaces = &moved["json"]["outputs"][0]["workspaces"];
    let web = workspaces
        .as_array()
        .expect("a list")
        .iter()
        .find(|workspace| workspace["name"] == json!("web"))
        .unwrap_or_else(|| panic!("{moved}"));
    assert_eq!(web["windows"], json!([id]));
    let not_ours = mcp.call(
        "workspaces",
        json!({"action": "move_window", "seat": b, "window": id, "workspace": "x"}),
    );
    assert_eq!(not_ours["isError"], json!(true));

    // A call waiting on the seat fails when it closes, rather than wait out its time.
    mcp.send(&json!({"jsonrpc": "2.0", "id": 900, "method": "tools/call",
                     "params": modern(json!({"name": "windows", "arguments":
                         {"seat": a, "app_id": "never", "wait_ms": 40_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    mcp.send(&json!({"jsonrpc": "2.0", "id": 901, "method": "tools/call",
                     "params": modern(json!({"name": "seat", "arguments":
                         {"action": "close", "seat": a}}))}));
    let mut replies = Vec::new();
    let until = Instant::now() + Duration::from_secs(5);
    while replies.len() < 2 && Instant::now() < until {
        replies.extend(mcp.replies());
    }
    let reply = |id: u64| {
        replies
            .iter()
            .find(|reply| reply["id"] == json!(id))
            .map(|reply| crate::tool_result::with_json(reply["result"].clone()))
            .expect("a reply")
    };
    let closed = reply(901);
    assert_eq!(reply(900)["isError"], json!(true), "{replies:?}");
    assert_eq!(
        closed["json"],
        json!({"closed": a, "ended": [], "ended_count": 0, "left_running": [],
               "left_running_count": 0})
    );
    let stale = mcp.call("keyboard", json!({"action": "tap", "seat": a, "keys": "a"}));
    assert_eq!(stale["isError"], json!(true));
    let text = stale["content"][0]["text"].as_str().expect("a reason");
    assert!(text.contains("no seat 2"), "{text}");
    assert_eq!(mcp.server.compositor().windows(), Vec::new());
}

/// `outputs configure` gives an output another mode, each value left out its own, and answers
/// with the output as `list` gives it; the seat's output on its right moves with its right
/// edge. A rate alone keeps its VRR range, which a rate too low for it refuses. A mode refused
/// (scale 0, a rate past 1,000 Hz, a range too narrow, an unknown output, a call without its
/// output) is a tool error, and the outputs stay as they were.
#[test]
fn outputs_are_configured_whole_or_not_at_all() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 1920, "height": 1080, "rate": 60, "scale": 1}),
    );
    let seat = created["json"]["seat"].as_u64().expect("a handle");
    let side = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 640, "height": 480, "rate": 60,
               "scale": 1}),
    );
    assert_eq!(side["json"]["output"]["logical"]["x"], json!(1920.0));
    let configure = |mcp: &mut Mcp, values: Value| {
        let mut arguments = json!({"action": "configure", "seat": seat, "output": 1});
        for (key, value) in values.as_object().expect("an object") {
            arguments[key] = value.clone();
        }
        mcp.call("outputs", arguments)
    };
    let side_x = |mcp: &mut Mcp| {
        let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
        listed["json"]["outputs"][1]["logical"]["x"].clone()
    };

    let larger = configure(&mut mcp, json!({"width": 2560, "height": 1440}));
    assert_eq!(larger["isError"], json!(false), "{larger}");
    let output = &larger["json"]["output"];
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    assert_eq!(output, &listed["json"]["outputs"][0]);
    assert_eq!(
        (
            &output["width"],
            &output["height"],
            &output["refresh_mhz"],
            &output["scale"]
        ),
        (&json!(2560), &json!(1440), &json!(60_000), &json!(1.0))
    );
    assert_eq!(
        output["logical"],
        json!({"x": 0.0, "y": 0.0, "width": 2560.0, "height": 1440.0})
    );
    assert_eq!(side_x(&mut mcp), json!(2560.0));

    let scaled = configure(&mut mcp, json!({"scale": 2}));
    let output = &scaled["json"]["output"];
    assert_eq!(output["width"], json!(2560));
    assert_eq!(output["logical"]["width"], json!(1280.0));
    assert_eq!(side_x(&mut mcp), json!(1280.0));

    let vrr = configure(&mut mcp, json!({"rate": 120, "vrr_min": 48, "hdr": true}));
    let output = &vrr["json"]["output"];
    assert_eq!(output["vrr"], json!({"min": 48.0, "max": 120.0}), "{vrr}");
    assert_eq!(output["hdr"], json!("PG32UCDM"));
    let faster = configure(&mut mcp, json!({"rate": 144}));
    let output = &faster["json"]["output"];
    assert_eq!(
        output["vrr"],
        json!({"min": 48.0, "max": 144.0}),
        "{faster}"
    );
    assert_eq!(output["hdr"], json!("PG32UCDM"));

    let before = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    for (values, reason) in [
        (json!({"scale": 0}), "scale of 0"),
        (json!({"rate": 5000}), "5000 Hz"),
        (json!({"rate": 60}), "VRR range of 48 to 60 Hz"),
        (json!({"vrr_min": 100}), "VRR range of 100 to 144 Hz"),
        (json!({"output": 9}), "no output 9"),
    ] {
        let refused = configure(&mut mcp, values.clone());
        assert_eq!(refused["isError"], json!(true), "{values}: {refused}");
        let text = refused["content"][0]["text"].as_str().expect("a reason");
        assert!(text.contains(reason), "{values}: {text}");
    }
    let without_output = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "scale": 1}),
    );
    assert_eq!(without_output["isError"], json!(true));
    let after = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    assert_eq!(after["json"], before["json"]);
}

/// An output configured while a `windows` call waits leaves the call waiting, unanswered until
/// its window comes; it is then answered with the window where the new mode places it: at
/// scale 2, half of 1920 units less the gaps, 936 wide.
#[test]
fn a_waiting_windows_call_outlives_its_outputs_new_mode() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    mcp.send(&json!({"jsonrpc": "2.0", "id": 400, "method": "tools/call",
                      "params": modern(json!({"name": "windows", "arguments": {
                          "seat": seat, "app_id": "org.example.Late", "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());

    let configured = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "scale": 2}),
    );
    assert_eq!(configured["isError"], json!(false), "{configured}");
    assert_eq!(
        configured["json"]["output"]["logical"]["width"],
        json!(1920.0)
    );
    crate::run_armed_deadlines(mcp.server.compositor());
    assert_eq!(mcp.replies(), Vec::<Value>::new());

    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = client.create_window();
    client.set_app_id_and_title(window, "org.example.Late", "Late");
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    let asked = client
        .window(window)
        .configures
        .last()
        .expect("a configure")
        .clone();
    assert_eq!((asked.width, asked.height), (936, 1048));
    client.ack(window);
    client.attach(window, asked.width, asked.height, RED);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());
    let found = mcp.reply_to(400);
    let windows = &crate::tool_result::result_json(&found["result"])["windows"].clone();
    assert_eq!(windows[0]["app_id"], json!("org.example.Late"));
    assert_eq!(
        windows[0]["rect"],
        json!({"x": 16.0, "y": 16.0, "width": 936.0, "height": 1048.0})
    );
}

/// `outputs configure` with `vrr_min: 0` runs a VRR output at a fixed rate, which then takes a
/// rate below twice its old range's least; `create` refuses 0.
#[test]
fn vrr_min_0_turns_vrr_off_in_configure_alone() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 1920, "height": 1080, "rate": 144, "scale": 1,
               "vrr_min": 48}),
    );
    let seat = created["json"]["seat"].as_u64().expect("a handle");
    let low = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "rate": 60}),
    );
    assert_eq!(low["isError"], json!(true), "{low}");

    let off = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "vrr_min": 0}),
    );
    let output = &off["json"]["output"];
    assert_eq!(output["vrr"], Value::Null, "{off}");
    assert_eq!(output["refresh_mhz"], json!(144_000));
    let low = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "rate": 60}),
    );
    let output = &low["json"]["output"];
    assert_eq!(output["refresh_mhz"], json!(60_000), "{low}");
    assert_eq!(output["vrr"], Value::Null);
    let on = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "vrr_min": 24}),
    );
    assert_eq!(
        on["json"]["output"]["vrr"],
        json!({"min": 24.0, "max": 60.0}),
        "{on}"
    );

    let refused = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "vrr_min": 0}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
}

/// A `windows` call waiting for a window that is mapped but not yet placed is answered at the
/// arrangement that places it, after its output's change: with the place the new mode gives
/// it, at scale 2 half of 1920 units less the gaps, though the window opened at scale 1.5.
#[test]
fn a_waiting_windows_call_on_a_mapped_window_gets_its_place_in_the_new_mode() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = client.create_window();
    client.set_app_id_and_title(window, "org.example.Mapped", "Mapped");
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    // Mapped; placed only at the next refresh, which the manual clock has not reached.
    mcp.send(&json!({"jsonrpc": "2.0", "id": 410, "method": "tools/call",
                      "params": modern(json!({"name": "windows", "arguments": {
                          "seat": seat, "app_id": "org.example.Mapped", "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());

    let configured = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": 1, "scale": 2}),
    );
    assert_eq!(configured["isError"], json!(false), "{configured}");
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    crate::run_armed_deadlines(mcp.server.compositor());
    let found = mcp.reply_to(410);
    let windows = &crate::tool_result::result_json(&found["result"])["windows"].clone();
    assert_eq!(windows[0]["app_id"], json!("org.example.Mapped"));
    assert_eq!(
        windows[0]["place"],
        json!({"x": 16.0, "y": 16.0, "width": 936.0, "height": 1048.0})
    );
}

/// Maps a window of `client`, `app_id` and `title`, on its seat's focused output, and runs the
/// frames armed, so that the layout has placed it; returns its index in `client`.
fn open_placed_window(mcp: &mut Mcp, client: &mut Client, app_id: &str, title: &str) -> usize {
    let window = client.create_window();
    client.set_app_id_and_title(window, app_id, title);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());
    window
}

/// `windows` pages by window id: `limit` windows at most after the cursor `after`, by id, and
/// `next`, the last one given while more wait, else null. A window opened meanwhile, its id
/// larger, comes on a later page; one closed meanwhile is not listed. With neither argument,
/// every window, and no `next`.
#[test]
fn windows_pages_by_id() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let windows: Vec<usize> = (0..5)
        .map(|n| open_placed_window(&mut mcp, &mut client, "org.example.Pages", &format!("{n}")))
        .collect();
    let ids = |answer: &Value| -> Vec<u64> {
        answer["windows"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|window| window["id"].as_u64().expect("an id"))
            .collect()
    };
    let page = |mcp: &mut Mcp, arguments: Value| -> Value {
        let result = mcp.call("windows", arguments);
        assert_eq!(result["isError"], json!(false), "{result}");
        result["json"].clone()
    };

    let all = page(&mut mcp, json!({"seat": seat}));
    assert_eq!(ids(&all), [1, 2, 3, 4, 5], "{all}");
    assert!(all.get("next").is_none(), "{all}");

    let first = page(&mut mcp, json!({"seat": seat, "limit": 2}));
    assert_eq!((ids(&first), first["next"].clone()), (vec![1, 2], json!(2)));
    // Window 3 closes and a sixth opens before the next page.
    client.close(windows[2]);
    client.roundtrip(mcp.server.compositor());
    open_placed_window(&mut mcp, &mut client, "org.example.Pages", "5");
    let second = page(&mut mcp, json!({"seat": seat, "after": 2, "limit": 2}));
    assert_eq!(
        (ids(&second), second["next"].clone()),
        (vec![4, 5], json!(5))
    );
    let last = page(&mut mcp, json!({"seat": seat, "after": 5, "limit": 2}));
    assert_eq!((ids(&last), last["next"].clone()), (vec![6], Value::Null));
    let past = page(&mut mcp, json!({"seat": seat, "after": 6}));
    assert_eq!((ids(&past), past["next"].clone()), (vec![], Value::Null));

    // A page that waits is answered with the window opened past its cursor.
    mcp.send(&json!({"jsonrpc": "2.0", "id": 200, "method": "tools/call",
                      "params": modern(json!({"name": "windows",
                          "arguments": {"seat": seat, "after": 6, "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    open_placed_window(&mut mcp, &mut client, "org.example.Pages", "6");
    let waited = crate::tool_result::result_json(&mcp.reply_to(200)["result"]).clone();
    assert_eq!(
        (ids(&waited), waited["next"].clone()),
        (vec![7], Value::Null)
    );

    // The filters apply within the page: a page of app ids that match.
    let none = page(
        &mut mcp,
        json!({"seat": seat, "after": 0, "limit": 2, "app_id": "org.example.Other"}),
    );
    assert_eq!((ids(&none), none["next"].clone()), (vec![], Value::Null));

    for wrong in [json!(0), json!(MAX_WINDOWS_PER_PAGE + 1)] {
        let refused = mcp.call("windows", json!({"seat": seat, "limit": wrong}));
        assert_eq!(refused["isError"], json!(true), "{refused}");
    }
}

/// A `windows` reply whose windows' texts would pass 1 MiB stops before the window that would
/// pass it, whether the call pages or not, and gives `next`, so that reading on with `after`
/// lists every window once (ADR-0179); a call that waited for them is answered cut the same way.
/// Each window's title and application id are 512 bytes at Yuna's cut, of quotes and control
/// characters, on a workspace named with 256 of them: some 9 KB a window in the line, a page of
/// 128 some 1.2 MB.
#[test]
fn a_windows_reply_stops_before_1_mib_and_reads_on() {
    use yuna::mcp::MAX_TEXT_REPLY;
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let workspace = "\u{1}".repeat(MAX_WORKSPACE_NAME);
    for action in ["create", "focus"] {
        let done = mcp.call(
            "workspaces",
            json!({"action": action, "seat": seat, "name": workspace}),
        );
        assert_eq!(done["isError"], json!(false), "{done}");
    }
    let text = format!("\"{}\"", "\u{1}".repeat(600));
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let count = 170;
    // The first commits, then the first buffers, ten windows a round trip: the texts of more
    // would fill the socket's buffer before Yuna reads them.
    let mut opened = Vec::new();
    for _ in 0..count / 10 {
        for _ in 0..10 {
            let window = client.create_window();
            client.set_app_id_and_title(window, &text, &text);
            client.commit(window);
            opened.push(window);
        }
        client.roundtrip(mcp.server.compositor());
    }
    for windows in opened.chunks(10) {
        for &window in windows {
            client.ack(window);
            client.attach(window, 1, 1, RED);
            client.commit(window);
        }
        client.roundtrip(mcp.server.compositor());
    }
    // A call that waits: the windows are mapped, not yet placed, until the layout arranges them.
    mcp.send(&json!({"jsonrpc": "2.0", "id": 500, "method": "tools/call",
                      "params": modern(json!({"name": "windows",
                          "arguments": {"seat": seat, "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    crate::run_armed_deadlines(mcp.server.compositor());
    let waited = crate::tool_result::with_json(mcp.reply_to(500)["result"].clone());

    // The windows of a reply's result, its text block's bytes in the line, and its cursor.
    let page_of = |result: &Value| -> (Vec<u64>, usize, Value) {
        assert_eq!(result["isError"], json!(false), "{result}");
        let text = result["content"][0]["text"].as_str().expect("a text block");
        let cost = serde_json::to_string(text).expect("a string").len() - 2;
        let ids = result["json"]["windows"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|window| window["id"].as_u64().expect("an id"))
            .collect();
        (ids, cost, result["json"]["next"].clone())
    };
    let read = |mcp: &mut Mcp, arguments: Value| page_of(&mcp.call("windows", arguments));
    let all: Vec<u64> = (1..=count as u64).collect();
    // Without a page, every window would pass it: it stops, and gives next all the same.
    let (unpaged, cost, next) = read(&mut mcp, json!({"seat": seat}));
    eprintln!(
        "{} windows of {count}, a text block of {cost} bytes",
        unpaged.len()
    );
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    assert!((1..count).contains(&unpaged.len()), "{}", unpaged.len());
    assert_eq!(unpaged[..], all[..unpaged.len()]);
    assert_eq!(next, json!(unpaged.last()));
    // The call that waited was answered with the same windows, and next.
    let (waited, waited_cost, waited_next) = page_of(&waited);
    assert!(waited_cost <= MAX_TEXT_REPLY, "{waited_cost}");
    assert_eq!(waited, unpaged);
    assert_eq!(waited_next, next);
    let window = &mcp.call("windows", json!({"seat": seat}))["json"]["windows"][0];
    assert_eq!(window["title"].as_str().map(str::len), Some(512));
    assert_eq!(window["workspace"], json!(workspace));
    // A page of 128 would pass it too; reading on from each next lists every window once.
    let mut listed = Vec::new();
    let mut after = json!(0);
    let mut pages = 0;
    while !after.is_null() {
        let (ids, cost, next) = read(&mut mcp, json!({"seat": seat, "after": after}));
        assert!(cost <= MAX_TEXT_REPLY, "{cost}");
        if pages == 0 {
            assert!(ids.len() < MAX_WINDOWS_PER_PAGE, "{}", ids.len());
        }
        listed.extend(ids);
        after = next;
        pages += 1;
    }
    assert_eq!(listed, all);
    assert!(pages >= 2, "{pages}");
}

/// An `events` reply whose events would pass 1 MiB stops before the event that would pass it,
/// and gives the last event given as `next`, so that reading on from it gives every event once
/// (ADR-0179); a call that waited for them is answered cut the same way. Each window's title and
/// application id are 512 bytes of control characters at Yuna's cut: some 7 KB an opening in the
/// line, 170 openings some 1.2 MB, under the 256 events a reply gives at most.
#[test]
fn an_events_reply_stops_before_1_mib_and_reads_on() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let start = cursor(&mut mcp, seat);
    let openings = json!({"seat": seat, "after": start, "kinds": ["window_opened"]});
    let mut waiting = openings.clone();
    waiting["wait_ms"] = json!(10_000);
    mcp.send(&tool_request(500, "events", waiting));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    let text = "\u{1}".repeat(600);
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let count = 170;
    // The first commits, then the first buffers, ten windows a round trip, as in
    // `a_windows_reply_stops_before_1_mib_and_reads_on`: the compositor alone runs meanwhile,
    // and the server records every opening in its next round.
    let mut opened = Vec::new();
    for _ in 0..count / 10 {
        for _ in 0..10 {
            let window = client.create_window();
            client.set_app_id_and_title(window, &text, &text);
            client.commit(window);
            opened.push(window);
        }
        client.roundtrip(mcp.server.compositor());
    }
    for windows in opened.chunks(10) {
        for &window in windows {
            client.ack(window);
            client.attach(window, 1, 1, RED);
            client.commit(window);
        }
        client.roundtrip(mcp.server.compositor());
    }
    crate::run_armed_deadlines(mcp.server.compositor());
    let waited = crate::tool_result::with_json(mcp.reply_to(500)["result"].clone());

    // The events of a reply's result, its text block's bytes in the line, and its cursor.
    let read = |result: &Value| -> (Vec<u64>, usize, Value) {
        assert_eq!(result["isError"], json!(false), "{result:.300}");
        let text = result["content"][0]["text"].as_str().expect("a text block");
        let cost = serde_json::to_string(text).expect("a string").len() - 2;
        (seqs(&result["json"]), cost, result["json"]["next"].clone())
    };
    let (first, cost, next) = read(&waited);
    eprintln!(
        "{} openings of {count}, a text block of {cost} bytes",
        first.len()
    );
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    assert!((1..count).contains(&first.len()), "{}", first.len());
    assert_eq!(next, json!(first.last()));
    assert_eq!(
        waited["json"]["events"][0]["title"].as_str().map(str::len),
        Some(512)
    );
    // Read now, the same events, cut at the same one.
    let (now, _, now_next) = read(&mcp.call("events", openings.clone()));
    assert_eq!((&now, &now_next), (&first, &next));
    let mut told = first;
    let mut after = next;
    loop {
        let mut arguments = openings.clone();
        arguments["after"] = after;
        let (seqs, cost, next) = read(&mcp.call("events", arguments));
        assert!(cost <= MAX_TEXT_REPLY, "{cost}");
        if seqs.is_empty() {
            break;
        }
        told.extend(seqs);
        after = next;
    }
    assert_eq!(told.len(), count);
    assert!(told.windows(2).all(|pair| pair[0] < pair[1]), "{told:?}");
}

/// The `n`th of the costliest names an agent may give a workspace: `MAX_WORKSPACE_NAME` control
/// characters that JSON writes in six bytes, `\u00XX`, each 7 in a reply's line, its first three
/// telling it apart.
fn costliest_workspace_name(n: usize) -> String {
    // Every control character but NUL and the five JSON writes in two bytes.
    let costly: Vec<char> = (1..0x20_u8)
        .filter(|byte| !matches!(byte, 0x08 | b'\t' | b'\n' | 0x0C | b'\r'))
        .map(char::from)
        .collect();
    assert!(n < costly.len().pow(3), "{n}");
    let mut name = String::new();
    let mut rest = n;
    for _ in 0..3 {
        name.push(costly[rest % costly.len()]);
        rest /= costly.len();
    }
    name.extend(std::iter::repeat_n('\u{1}', MAX_WORKSPACE_NAME - 3));
    name
}

/// `workspaces` answers every action with the seat's workspaces, which stop before the one that
/// would take its text block past 1 MiB, those left out counted in `left_out_workspaces`
/// (ADR-0179): 4,200 workspaces of the costliest names, some 1,850 bytes each in the line, would
/// pass the 7 MiB a reply may take, and an action applied would be answered by the backstop's
/// failure. A workspace created, then shown, past the cut is created, then shown, each answer
/// giving the layout's first workspaces and counting the rest; a list within the bound has no
/// count.
#[test]
fn a_workspaces_reply_stops_before_1_mib_and_its_action_is_applied() {
    use yuna::mcp::{MAX_REPLY, MAX_TEXT_REPLY};
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let listed = mcp.call("workspaces", json!({"action": "list", "seat": seat}));
    assert_eq!(listed["isError"], json!(false), "{listed}");
    assert_eq!(listed["json"].get("left_out_workspaces"), None, "{listed}");
    let output = OutputId(
        listed["json"]["outputs"][0]["output"]
            .as_u64()
            .expect("the seat's output"),
    );
    let count = 4_200;
    for n in 0..count {
        mcp.server
            .compositor()
            .command(
                Caller::on_seat(SeatId(seat)),
                Command::AddWorkspace {
                    name: costliest_workspace_name(n),
                    output: None,
                },
            )
            .expect("a workspace");
    }
    // The layout's workspaces of the seat's one output: their ids, and the id of the one named
    // `name` with whether it is shown.
    let layout = |mcp: &mut Mcp, name: &str| -> (Vec<u64>, Option<(u64, bool)>) {
        let workspaces = mcp
            .server
            .compositor()
            .layout()
            .workspaces(output)
            .expect("the output's workspaces");
        let named = workspaces
            .iter()
            .find(|workspace| workspace.name.as_deref() == Some(name))
            .map(|workspace| (workspace.id.0, workspace.shown));
        (
            workspaces.iter().map(|workspace| workspace.id.0).collect(),
            named,
        )
    };
    // A reply's workspaces, its text block's bytes in the line, its count left out, and what
    // its last workspace costs in the line.
    let read = |result: &Value| -> (Vec<u64>, usize, usize, usize) {
        assert_eq!(result["isError"], json!(false), "{result:.300}");
        let text = result["content"][0]["text"].as_str().expect("a text block");
        let cost = serde_json::to_string(text).expect("a string").len() - 2;
        let outputs = result["json"]["outputs"].as_array().expect("outputs");
        assert_eq!(outputs.len(), 1, "{result:.300}");
        let workspaces = outputs[0]["workspaces"].as_array().expect("a list");
        let ids = workspaces
            .iter()
            .map(|workspace| workspace["id"].as_u64().expect("an id"))
            .collect();
        let last = workspaces.last().expect("a workspace").to_string();
        let last_cost = last.len() + last.matches(['"', '\\']).count();
        let left_out = result["json"]["left_out_workspaces"]
            .as_u64()
            .map_or(0, |count| count as usize);
        (ids, cost, left_out, last_cost)
    };

    let added = costliest_workspace_name(count);
    let created = mcp.call(
        "workspaces",
        json!({"action": "create", "seat": seat, "name": added}),
    );
    let (given, cost, left_out, per_workspace) = read(&created);
    let (all, named) = layout(&mut mcp, &added);
    let (added_id, shown) = named.expect("the workspace was created");
    assert!(!shown);
    eprintln!(
        "{} workspaces of {}, a text block of {cost} bytes, {per_workspace} a workspace",
        given.len(),
        all.len()
    );
    assert!(all.len() > count, "{}", all.len());
    assert!(all.len() * per_workspace > MAX_REPLY, "{per_workspace}");
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    // Not one workspace more, its comma included, would have fitted beside the widest count the
    // cut keeps room for.
    let count_room = u64::MAX.to_string().len() - left_out.to_string().len();
    assert!(
        cost + count_room + 1 + per_workspace > MAX_TEXT_REPLY,
        "{cost}"
    );
    assert_eq!(given[..], all[..given.len()]);
    assert_eq!(left_out, all.len() - given.len());
    assert!(!given.contains(&added_id));

    let focused = mcp.call(
        "workspaces",
        json!({"action": "focus", "seat": seat, "name": added}),
    );
    let (given, cost, left_out, _) = read(&focused);
    // Read again: an unnamed workspace left empty and no longer shown goes.
    let (all, named) = layout(&mut mcp, &added);
    assert_eq!(named, Some((added_id, true)));
    assert!(cost <= MAX_TEXT_REPLY, "{cost}");
    assert_eq!(given[..], all[..given.len()]);
    assert_eq!(left_out, all.len() - given.len());
}

/// `events`' answer to `arguments`, which must not fail.
fn events(mcp: &mut Mcp, arguments: Value) -> Value {
    let result = mcp.call("events", arguments);
    assert_eq!(result["isError"], json!(false), "{result}");
    result["json"].clone()
}

/// The kinds of an answer's events, in order.
fn kinds(answer: &Value) -> Vec<&str> {
    answer["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| event["kind"].as_str())
        .collect()
}

/// The seqs of an answer's events, in order.
fn seqs(answer: &Value) -> Vec<u64> {
    answer["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| event["seq"].as_u64())
        .collect()
}

/// Every reply that comes until the one to request `id`, that one included, within 5 s of real
/// time.
fn replies_until(mcp: &mut Mcp, id: u64) -> Vec<Value> {
    let until = Instant::now() + Duration::from_secs(5);
    let mut replies = Vec::new();
    while !replies.iter().any(|reply: &Value| reply["id"] == json!(id)) {
        assert!(
            Instant::now() < until,
            "no reply to request {id}: {replies:?}"
        );
        replies.extend(mcp.replies());
        std::thread::sleep(Duration::from_millis(1));
    }
    replies
}

/// The newest event's number, as an `events` call without `after` gives it.
fn cursor(mcp: &mut Mcp, seat: u64) -> u64 {
    events(mcp, json!({"seat": seat}))["next"]
        .as_u64()
        .expect("a cursor")
}

/// A window that opens, then closes, is told `window_opened`, placed and focused, then
/// `window_closed` and the focus gone, in order, each event's seq above the last.
#[test]
fn events_tell_a_window_opened_then_closed_in_order() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let start = cursor(&mut mcp, seat);
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = open_placed_window(&mut mcp, &mut client, "org.example.Events", "One");
    let opened = events(&mut mcp, json!({"seat": seat, "after": start}));
    assert_eq!(
        kinds(&opened),
        ["window_opened", "window_placed", "focus"],
        "{opened}"
    );
    let told = &opened["events"][0];
    assert_eq!(told["window"], json!(1));
    assert_eq!(told["app_id"], json!("org.example.Events"));
    assert_eq!(told["title"], json!("One"));
    assert_eq!(told["shell"], json!("xdg"));
    assert_eq!(told["pid"], json!(std::process::id()));
    assert!(told["time_ns"].is_u64());
    let placed = &opened["events"][1];
    assert_eq!(placed["output"], json!(1));
    assert_eq!(
        placed["place"],
        json!({"x": 16.0, "y": 16.0, "width": 1256.0, "height": 1408.0})
    );
    assert_eq!(opened["events"][2]["window"], json!(1));
    assert_eq!(opened["missed"], json!(0));

    client.close(window);
    client.roundtrip(mcp.server.compositor());
    let closed = events(
        &mut mcp,
        json!({"seat": seat, "after": opened["next"].clone()}),
    );
    assert_eq!(kinds(&closed), ["window_closed", "focus"], "{closed}");
    assert_eq!(closed["events"][0]["window"], json!(1));
    assert_eq!(closed["events"][1]["window"], Value::Null);
    let all = events(&mut mcp, json!({"seat": seat, "after": start}));
    let numbers = seqs(&all);
    assert_eq!(numbers.len(), 5, "{all}");
    assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]), "{all}");
    assert_eq!(all["next"], json!(numbers[4]));
}

/// A window that maps and closes in one round, before the server's end of round builds its
/// events, is told `window_opened`, with what it was, then `window_closed`: the compositor marks
/// it where it opens and where it closes, rather than the server compare two looks (ADR-0153).
#[test]
fn a_window_opened_and_closed_in_one_round_is_told_opened_then_closed() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let start = cursor(&mut mcp, seat);
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = client.create_window();
    client.set_app_id_and_title(window, "org.example.Brief", "Brief");
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    // Mapped by this commit, closed by the requests after it: the compositor reads both in one
    // round, and the server runs none of its own between them.
    client.commit(window);
    client.close(window);
    client.roundtrip(mcp.server.compositor());
    let told = events(&mut mcp, json!({"seat": seat, "after": start}));
    assert_eq!(kinds(&told), ["window_opened", "window_closed"], "{told}");
    let opened = &told["events"][0];
    assert_eq!(opened["window"], json!(1));
    assert_eq!(opened["app_id"], json!("org.example.Brief"));
    assert_eq!(opened["title"], json!("Brief"));
    assert_eq!(opened["shell"], json!("xdg"));
    assert_eq!(opened["pid"], json!(std::process::id()));
    assert_eq!(told["events"][1]["window"], json!(1));
    assert_eq!(told["missed"], json!(0));
}

/// A window's workspace by id, as `windows` gives it, `workspaces` gives the workspace's and
/// `window_placed` tells it; its state changed, told `window_state_changed` with all three
/// facts as `windows` gives them; `kinds` naming the new kinds (ADR-0182).
#[test]
fn events_tell_a_windows_state_and_its_workspace_by_id_as_windows_gives_them() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let start = cursor(&mut mcp, seat);
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut client, "org.example.State", "State");
    let listed = mcp.call("windows", json!({"seat": seat}));
    let window = listed["json"]["windows"][0].clone();
    let workspace_id = window["workspace_id"].clone();
    assert!(workspace_id.is_u64(), "{listed}");
    let workspaces = mcp.call("workspaces", json!({"action": "list", "seat": seat}));
    let shown = workspaces["json"]["outputs"][0]["workspaces"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|workspace| workspace["shown"] == json!(true))
        .cloned()
        .unwrap_or_else(|| panic!("{workspaces}"));
    assert_eq!(shown["id"], workspace_id, "{workspaces}");
    assert_eq!(shown["windows"], json!([window["id"]]), "{workspaces}");
    let placed = events(
        &mut mcp,
        json!({"seat": seat, "after": start, "kinds": ["window_placed"]}),
    );
    assert_eq!(
        placed["events"][0]["workspace_id"], workspace_id,
        "{placed}"
    );
    assert_eq!(placed["events"][0]["workspace"], Value::Null, "{placed}");

    let after = cursor(&mut mcp, seat);
    mcp.server
        .compositor()
        .command(
            Caller::on_seat(SeatId(seat)),
            Command::SetFloating {
                window: None,
                on: true,
            },
        )
        .expect("floated");
    crate::run_armed_deadlines(mcp.server.compositor());
    let told = events(
        &mut mcp,
        json!({"seat": seat, "after": after,
               "kinds": ["window_state_changed", "window_responsive"]}),
    );
    assert_eq!(kinds(&told), ["window_state_changed"], "{told}");
    let state = &told["events"][0];
    assert_eq!(state["window"], window["id"]);
    assert_eq!(
        (
            &state["floating"],
            &state["fullscreen"],
            &state["minimised"]
        ),
        (&json!(true), &json!(false), &json!(false)),
        "{told}"
    );
    let listed = mcp.call("windows", json!({"seat": seat}));
    let now = &listed["json"]["windows"][0];
    assert_eq!(
        (&now["floating"], &now["fullscreen"], &now["minimised"]),
        (&json!(true), &json!(false), &json!(false)),
        "{listed}"
    );
}

/// Each seat numbers its own events from 1: the first event of a seat made after another is
/// `seq` 1 too, and a cursor past a seat's newest event, one another seat's log could take, is
/// refused there, naming that seat's newest.
#[test]
fn each_seat_numbers_its_own_events() {
    let mut mcp = Mcp::new(ClockMode::Real);
    let a = mcp.seat();
    // A second output on seat a: its log holds more events than b's will.
    let added = mcp.call(
        "outputs",
        json!({"action": "create", "seat": a, "width": 64, "height": 64, "rate": 60,
               "scale": 1}),
    );
    assert_eq!(added["isError"], json!(false), "{added}");
    let b = mcp.seat();
    let seq_of_first = |mcp: &mut Mcp, seat: u64| -> u64 {
        let all = events(mcp, json!({"seat": seat, "after": 0}));
        seqs(&all)[0]
    };
    assert_eq!(seq_of_first(&mut mcp, a), 1);
    assert_eq!(seq_of_first(&mut mcp, b), 1);
    let newest_a = cursor(&mut mcp, a);
    let newest_b = cursor(&mut mcp, b);
    assert!(newest_a > newest_b, "a {newest_a}, b {newest_b}");
    let refused = mcp.call("events", json!({"seat": b, "after": newest_a}));
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let text = refused["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains(&format!("{newest_b}")), "{refused}");
    // The same cursor reads on seat a: nothing after its newest.
    let on_a = events(&mut mcp, json!({"seat": a, "after": newest_a}));
    assert_eq!(on_a["events"], json!([]), "{on_a}");
}

/// Without `after`, `events` gives no past event: it waits from now, and is answered once a
/// window opens, with that window's events alone. `kinds` keeps only the kinds it names; a kind
/// it does not know is refused.
#[test]
fn events_wait_from_now_and_kinds_filter_them() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut first = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut first, "org.example.First", "First");
    // An event of the past, which no call without `after` gives.
    let now = events(&mut mcp, json!({"seat": seat}));
    assert_eq!(now["events"], json!([]));
    assert!(now["next"].as_u64() > Some(0), "{now}");
    mcp.send(&json!({"jsonrpc": "2.0", "id": 700, "method": "tools/call",
                      "params": modern(json!({"name": "events", "arguments":
                          {"seat": seat, "wait_ms": 10_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(mcp.replies(), Vec::<Value>::new());

    let mut second = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut second, "org.example.Second", "Second");
    let waited = crate::tool_result::result_json(&mcp.reply_to(700)["result"]).clone();
    assert_eq!(kinds(&waited)[0], "window_opened", "{waited}");
    assert_eq!(waited["events"][0]["app_id"], json!("org.example.Second"));
    assert!(
        waited["events"]
            .as_array()
            .expect("a list")
            .iter()
            .all(|event| event["app_id"] != json!("org.example.First")),
        "{waited}"
    );
    assert_eq!(waited.get("timed_out"), None);

    let opened = events(
        &mut mcp,
        json!({"seat": seat, "after": 0, "kinds": ["window_opened"]}),
    );
    assert_eq!(
        kinds(&opened),
        ["window_opened", "window_opened"],
        "{opened}"
    );
    let focus = events(
        &mut mcp,
        json!({"seat": seat, "after": 0, "kinds": ["focus", "window_closed"]}),
    );
    assert_eq!(kinds(&focus), ["focus", "focus"], "{focus}");
    for wrong in [json!(["teleported"]), json!([]), json!("focus")] {
        let refused = mcp.call("events", json!({"seat": seat, "kinds": wrong}));
        assert_eq!(refused["isError"], json!(true), "{wrong}");
    }
    let ahead = mcp.call("events", json!({"seat": seat, "after": 1_000_000}));
    assert_eq!(ahead["isError"], json!(true));
    let too_long = mcp.call("events", json!({"seat": seat, "wait_ms": 60_000}));
    assert_eq!(too_long["isError"], json!(true));

    // A wait whose time is up says so.
    let quiet = events(
        &mut mcp,
        json!({"seat": seat, "kinds": ["client_left"], "wait_ms": 30}),
    );
    assert_eq!(quiet["events"], json!([]));
    assert_eq!(quiet["timed_out"], json!(true));
}

/// A title changed 1,500 times between two builds is one `window_changed`, with the last title.
#[test]
fn a_title_changed_1500_times_in_a_round_is_one_event() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = open_placed_window(&mut mcp, &mut client, "org.example.Titles", "title");
    let start = cursor(&mut mcp, seat);
    for n in 0..1_500 {
        client.set_app_id_and_title(window, "org.example.Titles", &format!("title {n}"));
    }
    client.roundtrip(mcp.server.compositor());
    let changed = events(
        &mut mcp,
        json!({"seat": seat, "after": start, "kinds": ["window_changed"]}),
    );
    assert_eq!(
        changed["events"].as_array().map(|events| events.len()),
        Some(1),
        "{changed}"
    );
    assert_eq!(changed["events"][0]["title"], json!("title 1499"));
    assert_eq!(changed["events"][0]["app_id"], json!("org.example.Titles"));
}

/// A seat's log keeps its last 1,024 events: a cursor older than them learns how many it
/// missed, and reads on, 256 a reply, from the oldest kept; a newer cursor missed none.
#[test]
fn a_cursor_older_than_the_log_is_told_what_it_missed() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    // Each output added with its workspace, then removed with it: 4,000 events, besides the
    // seat's first output and its workspace.
    for _ in 0..1_000 {
        let created = mcp.call(
            "outputs",
            json!({"action": "create", "seat": seat, "width": 64, "height": 64, "rate": 60,
                   "scale": 1}),
        );
        let output = created["json"]["output"]["id"].clone();
        let removed = mcp.call(
            "outputs",
            json!({"action": "remove", "seat": seat, "output": output}),
        );
        assert_eq!(removed["isError"], json!(false), "{removed}");
    }
    let newest = cursor(&mut mcp, seat);
    assert_eq!(newest, 4_002);
    let old = events(&mut mcp, json!({"seat": seat, "after": 0}));
    let kept = yuna::mcp::MAX_EVENTS as u64;
    assert_eq!(old["missed"], json!(newest - kept), "{}", old["missed"]);
    let numbers = seqs(&old);
    assert_eq!(numbers.len(), yuna::mcp::MAX_EVENTS_PER_REPLY);
    assert_eq!(numbers[0], newest - kept + 1);
    assert_eq!(old["next"], json!(numbers[numbers.len() - 1]));
    let on = events(
        &mut mcp,
        json!({"seat": seat, "after": old["next"].clone()}),
    );
    assert_eq!(on["missed"], json!(0));
    assert_eq!(seqs(&on)[0], numbers[numbers.len() - 1] + 1);
    assert_eq!(
        kinds(&on)[0..4],
        [
            "output_added",
            "workspace_added",
            "output_removed",
            "workspace_removed"
        ]
    );
}

/// A waiting `events` call fails when its seat closes, rather than wait out its time; one that
/// `notifications/cancelled` names is dropped unanswered, even once an event comes.
#[test]
fn a_waiting_events_call_fails_with_its_seat_and_is_dropped_when_cancelled() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    for id in [800, 801] {
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                          "params": modern(json!({"name": "events", "arguments":
                              {"seat": seat, "wait_ms": 10_000}}))}));
    }
    mcp.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                      "params": {"requestId": 801, "reason": "the test"}}),
    );
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut client, "org.example.Waited", "Waited");
    // Every reply up to 800's, and those after: a 801 answered with it would be among them.
    let mut replies = replies_until(&mut mcp, 800);
    std::thread::sleep(Duration::from_millis(20));
    replies.extend(mcp.replies());
    let answered = replies
        .iter()
        .find(|reply| reply["id"] == json!(800))
        .expect("800's reply");
    assert_eq!(
        kinds(&crate::tool_result::result_json(&answered["result"]))[0],
        "window_opened"
    );
    assert!(
        replies.iter().all(|reply| reply["id"] != json!(801)),
        "{replies:?}"
    );

    mcp.send(&json!({"jsonrpc": "2.0", "id": 802, "method": "tools/call",
                      "params": modern(json!({"name": "events", "arguments":
                          {"seat": seat, "kinds": ["output_added"], "wait_ms": 40_000}}))}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    mcp.send(&json!({"jsonrpc": "2.0", "id": 803, "method": "tools/call",
                      "params": modern(json!({"name": "seat", "arguments":
                          {"action": "close", "seat": seat}}))}));
    let mut replies = Vec::new();
    let until = Instant::now() + Duration::from_secs(5);
    while replies.len() < 2 && Instant::now() < until {
        replies.extend(mcp.replies());
    }
    let failed = replies
        .iter()
        .find(|reply| reply["id"] == json!(802))
        .unwrap_or_else(|| panic!("{replies:?}"));
    assert_eq!(failed["result"]["isError"], json!(true));
    let text = failed["result"]["content"][0]["text"]
        .as_str()
        .expect("a reason");
    assert!(text.contains("was closed"), "{text}");
    let stale = mcp.call("events", json!({"seat": seat}));
    assert_eq!(stale["isError"], json!(true));
}

/// An output removed is told `output_removed`, and each window it held `window_placed`: moved
/// to the seat's other output, on a workspace that output does not show (ADR-0018), so hidden,
/// with no output and no place.
#[test]
fn an_output_removed_is_told_with_each_window_it_moved() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let created = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 1280, "height": 720, "rate": 60,
               "scale": 1}),
    );
    let other = created["json"]["output"]["id"].clone();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut client, "org.example.A", "A");
    open_placed_window(&mut mcp, &mut client, "org.example.B", "B");
    let listed = mcp.call("windows", json!({"seat": seat}));
    for window in listed["json"]["windows"].as_array().expect("a list") {
        assert_eq!(window["output"], json!(1), "{listed}");
    }
    let start = cursor(&mut mcp, seat);
    let removed = mcp.call(
        "outputs",
        json!({"action": "remove", "seat": seat, "output": 1}),
    );
    assert_eq!(removed["isError"], json!(false), "{removed}");
    crate::run_armed_deadlines(mcp.server.compositor());
    let told = events(&mut mcp, json!({"seat": seat, "after": start}));
    let list = told["events"].as_array().expect("a list");
    assert_eq!(list[0]["kind"], json!("output_removed"), "{told}");
    assert_eq!(list[0]["output"], json!(1));
    let mut moved: Vec<&Value> = list
        .iter()
        .filter(|event| event["kind"] == json!("window_placed"))
        .map(|event| &event["window"])
        .collect();
    moved.sort_by_key(|window| window.as_u64());
    assert_eq!(moved, [&json!(1), &json!(2)], "{told}");
    assert!(
        list.iter()
            .filter(|event| event["kind"] == json!("window_placed"))
            .all(|event| event["output"] == Value::Null && event["place"] == Value::Null),
        "{told}"
    );
    let workspaces = mcp.call("workspaces", json!({"action": "list", "seat": seat}));
    let outputs = &workspaces["json"]["outputs"];
    assert_eq!(outputs[0]["output"], other, "{workspaces}");
    let held: Vec<u64> = outputs[0]["workspaces"]
        .as_array()
        .expect("a list")
        .iter()
        .flat_map(|workspace| workspace["windows"].as_array().cloned().unwrap_or_default())
        .filter_map(|window| window.as_u64())
        .collect();
    assert!(held.contains(&1) && held.contains(&2), "{workspaces}");
}

/// A client ended for a protocol error, a window's surface given a popup's role besides its
/// toplevel's, is told `client_left` with the error Yuna sent it: its interface, object, code
/// and message. A client of the test's own process has the test's pid, as its window had, and
/// belongs to no program.
#[test]
fn a_protocol_error_is_told_with_its_interface_code_and_message() {
    use crate::client::Parent;
    use wayland_protocols::xdg::shell::client::xdg_wm_base;

    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = open_placed_window(&mut mcp, &mut client, "org.example.Broken", "Broken");
    let start = cursor(&mut mcp, seat);
    client.create_popup_on_window_surface(window, Parent::Window(window));
    let error = client.protocol_error(mcp.server.compositor());
    assert_eq!(error.interface, "xdg_wm_base");
    drop(client);
    let told = events(
        &mut mcp,
        json!({"seat": seat, "after": start, "kinds": ["client_left", "window_closed"]}),
    );
    assert_eq!(kinds(&told), ["window_closed", "client_left"], "{told}");
    let left = &told["events"][1];
    assert_eq!(left["reason"], json!("protocol_error"));
    assert_eq!(left["pid"], json!(std::process::id()));
    assert_eq!(left["program"], Value::Null);
    let sent = &left["error"];
    assert_eq!(sent["interface"], json!("xdg_wm_base"), "{left}");
    assert_eq!(sent["code"], json!(xdg_wm_base::Error::Role as u32));
    assert!(sent["object"].as_u64() > Some(1), "{left}");
    assert!(
        sent["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()),
        "{left}"
    );
}

/// A client that stops reading, as a frozen program does, while its seat types to it, fills its
/// connection's buffers, 1 MiB of them Yuna's (ADR-0136), a few calls of `type` of
/// [`yuna::MAX_TYPED`] characters: the display closes it, and `events` tells `client_left` with
/// reason `closed` and no error.
#[test]
fn a_client_that_reads_nothing_while_it_is_typed_to_is_told_closed() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let name = format!("agent-{seat}");
    let mut client =
        crate::input_client::InputClient::connect(mcp.server.compositor(), SeatId(seat), &name);
    let window = client.client.create_window();
    client.client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.client.ack(window);
    client.client.attach(window, 400, 300, RED);
    client.client.commit(window);
    client.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());
    mcp.call(
        "pointer",
        json!({"action": "click", "seat": seat, "x": 26, "y": 26}),
    );
    crate::run_armed_deadlines(mcp.server.compositor());
    client.roundtrip(mcp.server.compositor());
    let start = cursor(&mut mcp, seat);
    // From now on the client reads nothing: each key typed waits in its socket.
    let text = "a".repeat(yuna::MAX_TYPED);
    let mut calls = 0;
    let left = loop {
        assert!(calls < 50, "the client was never closed");
        let typed = mcp.call(
            "keyboard",
            json!({"action": "type", "seat": seat, "text": text}),
        );
        assert_eq!(typed["isError"], json!(false), "{typed}");
        calls += 1;
        let told = events(
            &mut mcp,
            json!({"seat": seat, "after": start, "kinds": ["client_left"]}),
        );
        if let Some(left) = told["events"].as_array().and_then(|events| events.first()) {
            break left.clone();
        }
    };
    eprintln!(
        "the client was closed after {calls} calls of {} keys",
        yuna::MAX_TYPED
    );
    assert_eq!(left["reason"], json!("closed"), "{left}");
    assert_eq!(left["error"], Value::Null);
}

/// A seat that holds its bound of clients refuses the connections its socket takes, and tells
/// its agent `client_refused`, with the bound and how many it refused since its last such event,
/// at most once a second: a burst of refusals within a second is told once, by its first; the
/// first refusal of a burst a second later tells the rest of the first and itself. The socket is
/// the compositor's own (`listen_for_seat`), which needs no reaping of children, unlike the one
/// `seat create` makes in `yuna mcp`. It runs in a process of its own, as the other stories of
/// 257 clients do (`client_bound.rs`).
#[test]
fn refused_connections_are_told_once_a_second_at_most() {
    use yuna::MAX_CLIENTS_PER_SEAT;

    if !crate::in_its_own_process(
        "mcp::refused_connections_are_told_once_a_second_at_most",
        &[],
    ) {
        return;
    }
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let folder = crate::x11_windows::Folder::new("client-bound-mcp");
    let path = folder.0.join("seat");
    let compositor = mcp.server.compositor();
    compositor
        .listen_for_seat(SeatId(seat), path.clone())
        .expect("the seat listens");
    let _clients: Vec<UnixStream> = (0..MAX_CLIENTS_PER_SEAT)
        .map(|_| {
            compositor
                .connect_client_to(SeatId(seat))
                .expect("a client within the bound connects")
        })
        .collect();
    let start = cursor(&mut mcp, seat);
    let refuse = |mcp: &mut Mcp| {
        let mut refused = UnixStream::connect(&path).expect("the socket takes the connection");
        mcp.replies();
        let mut byte = [0_u8; 1];
        refused
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("a timeout");
        assert_eq!(refused.read(&mut byte).ok(), Some(0), "closed at once");
    };
    let refused_told = |mcp: &mut Mcp| {
        events(
            mcp,
            json!({"seat": seat, "after": start, "kinds": ["client_refused"]}),
        )
    };

    let first_burst = Instant::now();
    refuse(&mut mcp);
    // Yuna told the first refusal before this instant: a second after it, the next is told.
    let first_told = Instant::now();
    for _ in 0..4 {
        refuse(&mut mcp);
    }
    assert!(
        first_burst.elapsed() < Duration::from_secs(1),
        "the first burst took {:?}: a second passed within it",
        first_burst.elapsed()
    );
    let told = refused_told(&mut mcp);
    assert_eq!(kinds(&told), ["client_refused"], "{told}");
    let event = &told["events"][0];
    assert_eq!(event["bound"], json!(MAX_CLIENTS_PER_SEAT), "{event}");
    assert_eq!(event["refused"], json!(1), "{event}");

    std::thread::sleep(Duration::from_secs(1).saturating_sub(first_told.elapsed()));
    // No timer tells the rest of the first burst: it waits for a later refusal. The debt gives
    // it to M2.12e.
    let told = refused_told(&mut mcp);
    assert_eq!(kinds(&told), ["client_refused"], "{told}");
    for _ in 0..3 {
        refuse(&mut mcp);
    }
    let told = refused_told(&mut mcp);
    assert_eq!(kinds(&told), ["client_refused", "client_refused"], "{told}");
    assert_eq!(told["events"][1]["refused"], json!(4 + 1), "{told}");
}

/// A window is read for events only when something events tell of it may have changed: a client
/// drawing frame after frame, as a game does, while its title, place and focus stay, makes the
/// server's builds read no window; a title it changes makes them read that window alone, not the
/// other one open (`Compositor::windows_described_for_events`).
#[test]
fn a_client_that_only_draws_makes_no_look() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut client, "org.example.Other", "Other");
    let window = open_placed_window(&mut mcp, &mut client, "org.example.Game", "Game");
    cursor(&mut mcp, seat);
    let described = mcp.server.compositor().windows_described_for_events();
    for colour in [RED, crate::BLUE, RED, crate::BLUE] {
        client.attach(window, crate::TILE.0, crate::TILE.1, colour);
        client.damage(window, crate::TILE.0, crate::TILE.1);
        client.commit(window);
        client.roundtrip(mcp.server.compositor());
        crate::run_armed_deadlines(mcp.server.compositor());
        assert_eq!(mcp.replies(), Vec::<Value>::new());
    }
    assert_eq!(
        mcp.server.compositor().windows_described_for_events(),
        described,
        "a frame made a window read"
    );
    client.set_app_id_and_title(window, "org.example.Game", "Game, paused");
    client.roundtrip(mcp.server.compositor());
    mcp.replies();
    assert_eq!(
        mcp.server.compositor().windows_described_for_events(),
        described + 1
    );
}

/// A waiting call whose cursor is older than its seat's log is answered at once, with what it
/// missed, rather than wait for an event that may have been dropped.
#[test]
fn a_wait_whose_cursor_missed_events_is_answered_at_once() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let old = cursor(&mut mcp, seat);
    for _ in 0..(yuna::mcp::MAX_EVENTS / 2 + 1) {
        let created = mcp.call(
            "outputs",
            json!({"action": "create", "seat": seat, "width": 64, "height": 64, "rate": 60,
                   "scale": 1}),
        );
        let output = created["json"]["output"]["id"].clone();
        mcp.call(
            "outputs",
            json!({"action": "remove", "seat": seat, "output": output}),
        );
    }
    mcp.send(&json!({"jsonrpc": "2.0", "id": 900, "method": "tools/call",
                      "params": modern(json!({"name": "events", "arguments":
                          {"seat": seat, "after": old, "kinds": ["client_left"],
                           "wait_ms": 40_000}}))}));
    let answered = mcp.replies();
    assert_eq!(answered.len(), 1, "it waits");
    let answer = &crate::tool_result::result_json(&answered[0]["result"]).clone();
    assert_eq!(answer["events"], json!([]), "{answer}");
    assert!(answer["missed"].as_u64() > Some(0), "{answer}");
    assert_eq!(answer.get("timed_out"), None);
}

/// `windows`' and `events`' waiting calls count together against the bounds of the calls that
/// wait, what they reserve, 1 MiB each, filling 32 MiB before 64 wait: once they fill it, taken
/// in turn, the next of either is refused.
#[test]
fn windows_and_events_waits_share_one_bound() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    for id in 0..MAX_WAITING_CALLS {
        let (name, arguments) = if id % 2 == 0 {
            ("windows", json!({"seat": seat, "wait_ms": 10_000}))
        } else {
            ("events", json!({"seat": seat, "wait_ms": 10_000}))
        };
        mcp.send(
            &json!({"jsonrpc": "2.0", "id": id + 1_000, "method": "tools/call",
                          "params": modern(json!({"name": name, "arguments": arguments}))}),
        );
    }
    let refused = mcp.replies();
    let waiting = MAX_WAITING_CALLS - refused.len();
    assert_eq!(waiting, 31);
    for (reply, id) in refused.iter().zip(1_000 + waiting..) {
        assert_eq!(reply["id"], json!(id));
        assert!(
            failure_text(reply).contains("31 calls that wait"),
            "{reply:.300}"
        );
    }
    let windows = mcp.call("windows", json!({"seat": seat, "wait_ms": 10_000}));
    assert_eq!(windows["isError"], json!(true), "{windows}");
    let events = mcp.call("events", json!({"seat": seat, "wait_ms": 10_000}));
    assert_eq!(events["isError"], json!(true), "{events}");
}

/// A workspace's name is bounded where `windows` repeats it (Stage 1's audit, m1.13-audit-mcp-5):
/// each window's entry of `windows` gives its workspace's name whole, in its structured content
/// and its text, so that a name bounded by a request's line alone, 600 KiB here, made the reply
/// to one call grow with the name times the windows, past the replies that may wait,
/// `MAX_QUEUED_OUTPUT`, with 30 windows already. Such a name is refused, plainly; a name at the
/// bound, repeated by 30 windows, keeps the reply under.
#[test]
fn a_workspaces_name_is_bounded_where_windows_repeats_it() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let long = "w".repeat(600 << 10);
    let id = 900;
    let sending = mcp.send_on_thread(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": modern(json!({"name": "workspaces",
            "arguments": {"action": "focus", "seat": seat, "name": long}}))
    }));
    let focused = mcp.reply_to(id);
    sending.join().expect("the request is sent");
    assert_eq!(
        focused["result"]["isError"],
        json!(true),
        "the long name is taken"
    );
    let at_bound = "w".repeat(MAX_WORKSPACE_NAME);
    let shown = mcp.call(
        "workspaces",
        json!({"action": "focus", "seat": seat, "name": at_bound}),
    );
    assert_eq!(shown["isError"], json!(false), "{shown}");
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    for n in 0..30 {
        open_placed_window(&mut mcp, &mut client, "org.example.Long", &n.to_string());
    }
    // The reply read here as bytes up to its newline: `Mcp::replies` scans all it holds at
    // each read, which takes long over tens of megabytes in a debug build.
    assert!(mcp.replies().is_empty());
    mcp.send(&json!({
        "jsonrpc": "2.0", "id": 901, "method": "tools/call",
        "params": modern(json!({"name": "windows", "arguments": {"seat": seat}}))
    }));
    let until = Instant::now() + Duration::from_secs(120);
    let mut bytes = 0;
    let mut buffer = vec![0; 1 << 20];
    'reading: loop {
        assert!(
            Instant::now() < until,
            "no whole reply in 120 s: {bytes} bytes"
        );
        mcp.server
            .dispatch(Some(Duration::ZERO))
            .expect("the server dispatches");
        loop {
            match mcp.replies.read(&mut buffer) {
                Ok(0) => break 'reading,
                Ok(read) => {
                    bytes += read;
                    if buffer[..read].contains(&b'\n') {
                        break 'reading;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => panic!("the reply cannot be read: {error}"),
            }
        }
    }
    eprintln!("`windows`' reply for 30 windows takes {bytes} bytes");
    assert!(
        bytes <= MAX_QUEUED_OUTPUT,
        "one reply of {bytes} bytes, past the {MAX_QUEUED_OUTPUT} that may wait"
    );
}

/// A workspace's name is `MAX_WORKSPACE_NAME` bytes at most wherever an agent names one:
/// `create`, `remove`, `focus` and `move_window` refuse a byte more plainly, and take a name at
/// the bound.
#[test]
fn a_workspaces_name_past_its_bound_is_refused_wherever_it_is_named() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(&mut mcp, &mut client, "org.example.Named", "Named");
    let listed = mcp.call("windows", json!({"seat": seat}));
    let window = listed["json"]["windows"][0]["id"].clone();
    assert!(window.is_u64(), "{listed}");
    let past = "p".repeat(MAX_WORKSPACE_NAME + 1);
    // Within the schema's `maxLength`, which counts characters, but past the bound in bytes.
    let past_in_bytes = "é".repeat(MAX_WORKSPACE_NAME / 2 + 1);
    let at = "a".repeat(MAX_WORKSPACE_NAME);
    let calls = |name: &str| {
        [
            json!({"action": "create", "seat": seat, "name": name}),
            json!({"action": "focus", "seat": seat, "name": name}),
            json!({"action": "move_window", "seat": seat, "window": window, "workspace": name}),
            json!({"action": "remove", "seat": seat, "name": name}),
        ]
    };
    for arguments in calls(&past).into_iter().chain(calls(&past_in_bytes)) {
        let refused = mcp.call("workspaces", arguments.clone());
        assert_eq!(refused["isError"], json!(true), "{arguments}: {refused}");
        let text = refused["content"][0]["text"].as_str().unwrap_or_default();
        assert!(
            text.contains(&format!("{MAX_WORKSPACE_NAME} bytes")),
            "{arguments}: {refused}"
        );
    }
    for arguments in calls(&at) {
        let taken = mcp.call("workspaces", arguments.clone());
        assert_eq!(taken["isError"], json!(false), "{arguments}: {taken}");
    }
}

/// An output's side is `MAX_OUTPUT_SIDE` pixels at most, and Yuna's outputs together hold
/// `MAX_OUTPUT_PIXELS` at most, the pixels of 16 outputs at 3840 × 2160: a mode past either,
/// made by `seat create` or `outputs create` or given by `outputs configure`, is refused plainly
/// before anything is made or changed. A side at the bound is taken, and an output configured is
/// counted with its new mode alone. The pixels' bound itself is checked to the pixel by the
/// dispatch's tests (`src/command.rs`), which allocate nothing: here, one output of
/// 8,192 × 8,192 costs 256 MiB.
#[test]
fn an_output_past_its_side_or_the_pixels_of_16_4k_outputs_is_refused() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let side = MAX_OUTPUT_SIDE;
    let refused_for = |result: &Value, figure: u64| {
        assert_eq!(result["isError"], json!(true), "{result}");
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains(&figure.to_string()), "{result}");
    };
    let wide = mcp.call(
        "seat",
        json!({"action": "create", "width": side + 1, "height": 1}),
    );
    refused_for(&wide, u64::from(side));
    assert_eq!(mcp.server.compositor().seats().len(), 1, "a seat was made");
    // At the side's bound: a square of 8,192 pixels, 67,108,864 of them.
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": side, "height": side, "rate": 60, "scale": 1}),
    );
    assert_eq!(created["isError"], json!(false), "{created}");
    let seat = created["json"]["seat"].as_u64().expect("a seat");
    let first = created["json"]["outputs"][0]["id"]
        .as_u64()
        .expect("its output");
    let tall = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": first, "height": side + 1}),
    );
    refused_for(&tall, u64::from(side));
    let tall_new = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 1, "height": side + 1}),
    );
    refused_for(&tall_new, u64::from(side));
    // One row of 8,192 past what is left of the pixels' bound: 8,192 × 8,009.
    let left = MAX_OUTPUT_PIXELS - u64::from(side) * u64::from(side);
    let rows = (left / u64::from(side)) as u32;
    let past = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": side, "height": rows + 1}),
    );
    refused_for(&past, MAX_OUTPUT_PIXELS);
    let small = mcp.call(
        "outputs",
        json!({"action": "create", "seat": seat, "width": 1, "height": 1}),
    );
    assert_eq!(small["isError"], json!(false), "{small}");
    let second = small["json"]["output"]["id"].as_u64().expect("an id");
    let grown = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": second, "width": side,
               "height": rows + 1}),
    );
    refused_for(&grown, MAX_OUTPUT_PIXELS);
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    let sizes: Vec<(Value, Value)> = listed["json"]["outputs"]
        .as_array()
        .expect("outputs")
        .iter()
        .map(|output| (output["width"].clone(), output["height"].clone()))
        .collect();
    assert_eq!(sizes, [(json!(side), json!(side)), (json!(1), json!(1))]);
    // Its rate changed, the large output is counted once, with its new mode: twice, it would
    // pass the bound.
    let retimed = mcp.call(
        "outputs",
        json!({"action": "configure", "seat": seat, "output": first, "rate": 120}),
    );
    assert_eq!(retimed["isError"], json!(false), "{retimed}");
}

/// A server holding the answers of calls that waited, made by [`hold_answers`].
struct HeldAnswers {
    /// The ids of the `windows` calls answered and held, in the order they were sent.
    waiting: Vec<u64>,
    /// How many requests for the list of tools were written, their ids from 1,000 up.
    count: usize,
    /// The bytes held for the answers, as `Server::promised` counts them.
    held: usize,
    /// The thread that writes those requests.
    writing: std::thread::JoinHandle<std::io::Result<()>>,
    /// The client whose window answered the calls, kept open.
    client: Client,
}

/// Makes `mcp`'s server hold answers, by `until`: 24 `windows` calls of a new seat wait for a
/// window; requests for the list of tools, twice as many as their replies take to fill
/// `MAX_QUEUED_OUTPUT`, are written on a thread of their own, never read, until the server stops
/// reading them; then a window opens that answers the calls, held, none queued.
fn hold_answers(mcp: &mut Mcp, until: Instant) -> HeldAnswers {
    let seat = mcp.seat();
    let waiting: Vec<u64> = (500..524).collect();
    for id in &waiting {
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": modern(json!({"name": "windows", "arguments":
                {"seat": seat, "app_id": "org.example.Held", "wait_ms": 40_000}}))}));
    }
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    let request = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list",
                         "params": modern(json!({}))});
    let reply_length = {
        let reply = mcp.request("tools/list", modern(json!({})));
        reply.to_string().len() + 1
    };
    let count = MAX_QUEUED_OUTPUT / reply_length * 2;
    let mut writer = mcp.requests.try_clone().expect("a second handle");
    let lines: String = (0..count)
        .map(|index| {
            let mut request = request.clone();
            request["id"] = json!(index + 1_000);
            request.to_string() + "\n"
        })
        .collect();
    let writing = std::thread::spawn(move || writer.write_all(lines.as_bytes()));
    while !mcp.server.input_paused() {
        assert!(Instant::now() < until, "the input was never paused");
        mcp.server
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the server dispatches");
    }
    let queued = mcp.server.queued_output();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    open_placed_window(mcp, &mut client, "org.example.Held", "Held");
    for _ in 0..10 {
        mcp.server
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the server dispatches");
    }
    assert_eq!(
        mcp.server.queued_output(),
        queued,
        "the waiting calls' answers were queued past the bound"
    );
    let held = mcp.server.promised();
    HeldAnswers {
        waiting,
        count,
        held,
        writing,
        client,
    }
}

/// The answers of calls that waited respect the replies that may wait: while
/// `MAX_QUEUED_OUTPUT` of replies wait for a client that does not read them, the 24 `windows`
/// calls a window answers are held, none written, their lines counted, in place of the 1 MiB
/// each reserved, among what Yuna holds for its client, and come once the client reads, in the
/// order they were answered, with every other reply.
#[test]
fn the_answers_of_waiting_calls_wait_while_16_mib_of_replies_wait() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let until = Instant::now() + Duration::from_secs(30);
    let HeldAnswers {
        waiting,
        count,
        held,
        writing,
        client: _client,
    } = hold_answers(&mut mcp, until);
    assert!((1..waiting.len() * 2_000).contains(&held), "{held}");

    let mut answered = Vec::new();
    let mut answered_bytes = 0;
    let mut listed = 0;
    while listed < count || answered.len() < waiting.len() {
        assert!(
            Instant::now() < until,
            "{listed} lists of {count}, {} answers",
            answered.len()
        );
        for reply in mcp.replies() {
            let id = reply["id"].as_u64().expect("an id");
            if id >= 1_000 {
                listed += 1;
                continue;
            }
            let windows = &crate::tool_result::result_json(&reply["result"])["windows"].clone();
            assert_eq!(windows[0]["app_id"], json!("org.example.Held"), "{reply}");
            answered.push(id);
            // serde_json writes a value one way: the line Yuna wrote.
            answered_bytes += reply.to_string().len() + 1;
        }
    }
    assert_eq!(answered, waiting);
    assert_eq!(held, answered_bytes);
    assert_eq!(mcp.server.promised(), 0);
    writing
        .join()
        .expect("the writer")
        .expect("every request was written");
}

/// The answers held when Yuna stops are written then (`Server::finish`), though the client has
/// read nothing: after the replies queued before them, each a whole line, in the order they were
/// answered, with the bytes Yuna counted for them.
#[test]
fn the_answers_held_are_written_in_order_when_yuna_stops() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let until = Instant::now() + Duration::from_secs(30);
    let HeldAnswers {
        waiting,
        held,
        writing,
        client: _client,
        ..
    } = hold_answers(&mut mcp, until);
    assert!((1..waiting.len() * 2_000).contains(&held), "{held}");
    let Mcp {
        server, replies, ..
    } = mcp;
    // The client reads only now, as Yuna stops: everything it is sent, to the end.
    replies.set_nonblocking(false).expect("blocking");
    let reader = std::thread::spawn(move || {
        let mut all = Vec::new();
        (&replies).read_to_end(&mut all).expect("the replies");
        all
    });
    assert_eq!(server.finish(), Stop::Signal);
    let all = reader.join().expect("the reader");
    assert_eq!(all.last(), Some(&b'\n'), "the last line was cut short");
    let replies: Vec<Value> = all
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("a reply is one JSON line"))
        .collect();
    let ids: Vec<u64> = replies
        .iter()
        .map(|reply| reply["id"].as_u64().expect("an id"))
        .collect();
    let listed = ids.iter().take_while(|&&id| id >= 1_000).count();
    assert!(listed > 0, "{ids:?}");
    let in_order: Vec<u64> = (1_000..1_000 + listed as u64)
        .chain(waiting.iter().copied())
        .collect();
    assert_eq!(ids, in_order);
    let mut answered_bytes = 0;
    for reply in &replies[listed..] {
        let windows = &crate::tool_result::result_json(&reply["result"])["windows"].clone();
        assert_eq!(windows[0]["app_id"], json!("org.example.Held"), "{reply}");
        // serde_json writes a value one way: the line Yuna wrote.
        answered_bytes += reply.to_string().len() + 1;
    }
    assert_eq!(held, answered_bytes);
    // Its requests were left unread: the writer ends once Yuna's end of them closes.
    let _ = writing.join().expect("the writer");
}

/// `frames` reads the frame that followed a pointer call and a client's new buffer: its causes,
/// the input it covers with the call that sent it, the commit with its window, and the refresh it
/// was shown at. A cursor past the newest frame, and an output the seat does not have, are
/// refused (ADR-0155).
#[test]
fn frames_tell_a_frames_inputs_commits_causes_and_presentation() {
    let mut mcp = Mcp::new(ClockMode::Manual);
    let seat = mcp.seat();
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = open_placed_window(&mut mcp, &mut client, "org.example.Frames", "frames");
    let listed = mcp.call("outputs", json!({"action": "list", "seat": seat}));
    let output = listed["json"]["outputs"][0]["id"].clone();
    let listed = mcp.call("windows", json!({"seat": seat}));
    let window_id = listed["json"]["windows"][0]["id"].clone();
    let now = mcp.call("frames", json!({"seat": seat, "output": output}));
    assert_eq!(now["json"]["frames"], json!([]), "{now}");
    let cursor = now["json"]["next"].as_u64().expect("a cursor");
    assert!(cursor >= 1, "{now}");

    // A move refused sends nothing, and records nothing; its call is told all the same.
    let refused = mcp.call(
        "pointer",
        json!({"action": "move", "seat": seat, "x": 100_000, "y": 100}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let reason = refused["content"][0]["text"].as_str().unwrap_or_default();
    assert!(reason.contains("(call "), "{reason}");
    let moved = mcp.call(
        "pointer",
        json!({"action": "move", "seat": seat, "x": 100, "y": 100}),
    );
    let call = moved["json"]["call"].clone();
    assert!(call.is_u64(), "{moved}");
    client.attach(window, crate::TILE.0, crate::TILE.1, crate::BLUE);
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    crate::run_armed_deadlines(mcp.server.compositor());

    let read = mcp.call(
        "frames",
        json!({"seat": seat, "output": output, "after": cursor}),
    );
    assert_eq!(read["isError"], json!(false), "{read}");
    let read = &read["json"];
    let frames = read["frames"].as_array().expect("frames");
    let drawn: Vec<&Value> = frames
        .iter()
        .filter(|frame| frame["outcome"] == json!("drawn"))
        .collect();
    let [frame] = drawn.as_slice() else {
        panic!("one frame drawn: {read}");
    };
    assert_eq!(frame["causes"], json!(["commit"]), "{read}");
    assert_eq!(frame["late"], json!(false));
    assert_eq!(frame["presented"], frame["boundary"]);
    assert!(frame["id"].is_u64());
    assert_eq!(read["missed"], json!(0));
    assert_eq!(read["next"], frames.last().expect("a frame")["seq"]);
    let inputs = read["inputs"].as_array().expect("inputs");
    assert_eq!(inputs.len(), 1, "{read}");
    assert_eq!(inputs[0]["kind"], json!("motion"));
    assert_eq!(inputs[0]["call"], call);
    assert_eq!(inputs[0]["device"], json!({"kind": "seat"}));
    let commits = read["commits"].as_array().expect("commits");
    assert_eq!(commits.len(), 1, "{read}");
    assert_eq!(commits[0]["window"], window_id);
    assert_eq!(commits[0]["content"], json!(true));
    assert_eq!(commits[0]["program"], Value::Null);

    let next = read["next"].as_u64().expect("a cursor");
    let past = mcp.call(
        "frames",
        json!({"seat": seat, "output": output, "after": next + 1}),
    );
    assert_eq!(past["isError"], json!(true), "{past}");
    let absent = output.as_u64().expect("an id") + 100;
    let unknown = mcp.call("frames", json!({"seat": seat, "output": absent}));
    assert_eq!(unknown["isError"], json!(true), "{unknown}");
}
