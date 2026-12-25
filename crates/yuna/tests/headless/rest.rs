//! The rest auditor through MCP's `rest`, in the test's own process (ADR-0062, point 7): at rest
//! nothing is named; a client that draws is named, with its process, its commits and the frames
//! they caused; a waiting call's timer is named, and a `rest` call's own is left out. Its
//! clients are the test's own, so no program names them: `tests/mcp.rs` names programs, and
//! `xwayland.rs` Xwayland's idle stop.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yuna::{ClockMode, RendererKind};
use yuna_types::SeatId;

use crate::RED;
use crate::client::Client;
use crate::mcp::{Mcp, modern};
use crate::renderer::test_renderer;

/// A seat of its own, with an output small enough for llvmpipe to draw at its rate in a debug
/// build: 640 × 480 at 60 Hz.
fn small_seat(mcp: &mut Mcp) -> u64 {
    let created = mcp.call(
        "seat",
        json!({"action": "create", "width": 640, "height": 480, "rate": 60, "scale": 1}),
    );
    assert_eq!(created["isError"], json!(false), "{created}");
    created["json"]["seat"].as_u64().expect("a handle")
}

/// Runs the loop until nothing is armed nor being drawn: the seat's first frame, and what follows
/// it, drawn.
fn settle(mcp: &mut Mcp) {
    let until = Instant::now() + Duration::from_secs(5);
    while mcp.server.compositor().next_deadline().is_some() || mcp.server.compositor().is_drawing()
    {
        assert!(Instant::now() < until, "the compositor never settled");
        mcp.replies();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Draws `window` with a new buffer and a frame callback, then runs the loop until it is called
/// back.
fn draw_and_wait(mcp: &mut Mcp, client: &mut Client, window: usize, colour: u32) {
    let called_back = client.window(window).frames.len();
    client.attach(window, 64, 64, colour);
    client.request_frame(window);
    client.commit(window);
    client.send();
    let until = Instant::now() + Duration::from_secs(5);
    while client.window(window).frames.len() == called_back {
        assert!(Instant::now() < until, "the window's frame never came");
        mcp.replies();
        client.read_events();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Opens a window on `seat`, its first buffer mapping it, then draws it once more, each frame
/// called back, and runs the loop until nothing is armed.
fn open_drawn_window(mcp: &mut Mcp, seat: u64) -> (Client, usize) {
    let mut client = Client::connect_to(mcp.server.compositor(), SeatId(seat));
    let window = client.create_window();
    client.commit(window);
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    draw_and_wait(mcp, &mut client, window, RED);
    // Its first configure after mapping, which a client acknowledges before drawing for it.
    client.roundtrip(mcp.server.compositor());
    client.ack(window);
    draw_and_wait(mcp, &mut client, window, 0xFF_00_00_FF);
    settle(mcp);
    (client, window)
}

/// Collects the replies to each of `ids`, whatever their order.
fn replies_to(mcp: &mut Mcp, ids: &[u64]) -> Vec<Value> {
    let mut found: Vec<Option<Value>> = vec![None; ids.len()];
    let until = Instant::now() + Duration::from_secs(5);
    while found.iter().any(Option::is_none) {
        assert!(Instant::now() < until, "no reply to one of {ids:?}");
        for reply in mcp.replies() {
            if let Some(index) = ids.iter().position(|id| reply["id"] == json!(id)) {
                found[index] = Some(reply);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    found.into_iter().flatten().collect()
}

/// Sends a `rest` call with `arguments` as request `id`, without waiting for its answer.
fn send_rest(mcp: &mut Mcp, id: u64, arguments: Value) {
    mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                     "params": modern(json!({"name": "rest", "arguments": arguments}))}));
}

/// What a result says that woke Yuna or drew: nothing, at rest.
fn named(result: &Value) -> Value {
    json!({
        "wakes": result["wakes"],
        "sources": result["sources"],
        "clients": result["clients"],
        "clients_gone": result["clients_gone"],
        "unnamed_client_wakes": result["unnamed_client_wakes"],
        "programs": result["programs"],
        "frames": result["frames"],
        "draw_causes": result["draw_causes"],
    })
}

fn nothing_named() -> Value {
    json!({
        "wakes": 0,
        "sources": [],
        "clients": [],
        "clients_gone": {"clients": 0, "wakes": 0, "commits": 0, "draws": 0},
        "unnamed_client_wakes": 0,
        "programs": [],
        "frames": 0,
        "draw_causes": [],
    })
}

/// The wakes of `source` in a result; 0 when it is not listed.
fn wakes_of(result: &Value, source: &str) -> u64 {
    result["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["source"] == json!(source))
        .map_or(0, |entry| entry["wakes"].as_u64().expect("a count"))
}

/// The frames of `cause` in a result; 0 when it is not listed.
fn frames_of(result: &Value, cause: &str) -> u64 {
    result["draw_causes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["cause"] == json!(cause))
        .map_or(0, |entry| entry["frames"].as_u64().expect("a count"))
}

/// A still window on its seat, its frame drawn and called back: one second of `rest` names
/// nothing that woke Yuna and nothing drawn, its own timer, and the wake it caused alone, left
/// out; every seat's names nothing either. Without `wait_ms`, what was counted since Yuna started:
/// the requests, the seat's first frame, the window's commits.
#[test]
fn at_rest_a_second_names_nothing_woken_and_nothing_drawn() {
    let mut mcp = Mcp::new(ClockMode::Real);
    let seat = small_seat(&mut mcp);
    let (_client, _window) = open_drawn_window(&mut mcp, seat);

    let began = Instant::now();
    let rested = mcp.call("rest", json!({"seat": seat, "wait_ms": 1000}));
    assert!(began.elapsed() >= Duration::from_secs(1), "{rested}");
    let rested = &rested["json"];
    assert_eq!(named(rested), nothing_named(), "{rested}");
    assert_eq!(rested["seat"], json!(seat));
    assert_eq!(rested["wait_ms"], json!(1000));
    let since = rested["since_ns"].as_u64().expect("a time");
    let now = rested["now_ns"].as_u64().expect("a time");
    assert!(now >= since + 1_000_000_000, "{rested}");

    let everyone = mcp.call("rest", json!({"wait_ms": 1000}))["json"].clone();
    assert_eq!(named(&everyone), nothing_named(), "{everyone}");
    assert_eq!(everyone["seat"], Value::Null);

    let started = mcp.call("rest", json!({}))["json"].clone();
    assert_eq!(started["wait_ms"], Value::Null);
    assert!(wakes_of(&started, "mcp_input") >= 4, "{started}");
    assert!(wakes_of(&started, "waiting_call") >= 2, "{started}");
    assert_eq!(frames_of(&started, "first_frame"), 1, "{started}");
    // The output's creation is a change of the layout, drawn with its first frame. The window's
    // first buffer, which opened it, is its client's commit, never a change of the layout
    // (ADR-0155): the one change of the layout is the output's.
    assert_eq!(frames_of(&started, "layout_change"), 1, "{started}");
    assert!(frames_of(&started, "commit") >= 1, "{started}");
    let pid = std::process::id();
    let client = &started["clients"][0];
    assert_eq!(client["pid"], json!(pid), "{started}");
    assert_eq!(client["seat"], json!(seat));
    assert_eq!(client["program"], Value::Null);
    assert_eq!(client["xwayland"], json!(false));
    assert!(client["commits"].as_u64() >= Some(3), "{started}");
    assert!(client["draws"].as_u64() >= Some(1), "{started}");
}

/// A client that draws as fast as its frames are called back is named by its process and seat,
/// with its commits and the frames they caused; the frames counted are the commit's, and the
/// clients' source counts its wakes. The window's own counts are its alone: what the client did
/// before is not in them.
#[test]
fn a_client_that_animates_is_named_with_its_commits_as_the_frames_cause() {
    let mut mcp = Mcp::new(ClockMode::Real);
    let seat = small_seat(&mut mcp);
    let (mut client, window) = open_drawn_window(&mut mcp, seat);
    send_rest(&mut mcp, 900, json!({"seat": seat, "wait_ms": 2000}));
    // As though the last frame had just been called back: the first draws at once.
    let mut called_back = client.window(window).frames.len() - 1;
    let mut drawn = 0;
    let until = Instant::now() + Duration::from_secs(10);
    let reply = loop {
        assert!(Instant::now() < until, "no answer to rest");
        if let Some(reply) = mcp.replies().into_iter().find(|r| r["id"] == json!(900)) {
            break reply;
        }
        client.read_events();
        if client.window(window).frames.len() > called_back {
            called_back = client.window(window).frames.len();
            let colour = if drawn % 2 == 0 { 0xFF_00_00_FF } else { RED };
            client.attach(window, 64, 64, colour);
            client.request_frame(window);
            client.commit(window);
            client.send();
            drawn += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let window_counts = &crate::tool_result::result_json(&reply["result"]).clone();
    let clients = window_counts["clients"].as_array().expect("clients");
    assert_eq!(clients.len(), 1, "{window_counts}");
    let named = &clients[0];
    assert_eq!(named["pid"], json!(std::process::id()));
    assert_eq!(named["seat"], json!(seat));
    let commits = named["commits"].as_u64().expect("commits");
    let draws = named["draws"].as_u64().expect("draws");
    let wakes = named["wakes"].as_u64().expect("wakes");
    eprintln!("in 2 s: {drawn} frames sent, {commits} commits, {draws} draws, {wakes} wakes");
    // Its rate follows the machine's load, a frame a second under a load of 38; each commit is a
    // new buffer, drawn once, the last one's frame and the one before the window's on either side
    // of it. With Vulkan, the client commits while its frame before is still drawn: two may be.
    let out = match test_renderer() {
        RendererKind::Gles => 1,
        RendererKind::Vulkan => 2,
    };
    assert!(commits >= 2 && draws >= 1, "{window_counts}");
    assert!(
        commits <= draws + out && draws <= commits + out && commits <= drawn + 1,
        "{window_counts}"
    );
    assert!(wakes >= draws, "{window_counts}");
    assert_eq!(frames_of(window_counts, "commit"), draws, "{window_counts}");
    assert!(
        window_counts["frames"].as_u64() >= Some(draws),
        "{window_counts}"
    );
    assert_eq!(wakes_of(window_counts, "clients"), wakes, "{window_counts}");
    assert_eq!(window_counts["unnamed_client_wakes"], json!(0));
}

/// A `windows` call's timer, which ends its wait 300 ms in, is named in a `rest` call's second,
/// alone: the `rest` call's own timer, and the wake it caused alone, are left out.
#[test]
fn a_waiting_calls_timer_is_named_and_the_rest_calls_own_left_out() {
    let mut mcp = Mcp::new(ClockMode::Real);
    let seat = small_seat(&mut mcp);
    settle(&mut mcp);
    mcp.send(&json!({"jsonrpc": "2.0", "id": 800, "method": "tools/call",
                     "params": modern(json!({"name": "windows", "arguments":
                         {"seat": seat, "app_id": "none", "wait_ms": 300}}))}));
    send_rest(&mut mcp, 801, json!({"wait_ms": 1000}));
    let timed_out = mcp.reply_to(800);
    assert_eq!(
        crate::tool_result::result_json(&timed_out["result"])["timed_out"],
        json!(true)
    );
    let window_counts = crate::tool_result::result_json(&mcp.reply_to(801)["result"]).clone();
    assert_eq!(
        named(&window_counts),
        json!({
            "wakes": 1,
            "sources": [{"source": "waiting_call", "wakes": 1}],
            "clients": [],
            "clients_gone": {"clients": 0, "wakes": 0, "commits": 0, "draws": 0},
            "unnamed_client_wakes": 0,
            "programs": [],
            "frames": 0,
            "draw_causes": [],
        }),
        "{window_counts}"
    );
}

/// A `rest` call that waits counts among the calls that wait, and what it reserves for its
/// answer among what they reserve; it fails when its seat closes, and is dropped unanswered when
/// cancelled; a seat that does not exist and a wait out of range are refused.
#[test]
fn a_rest_call_waits_as_the_others_do() {
    let mut mcp = Mcp::new(ClockMode::Real);
    let seat = small_seat(&mut mcp);
    send_rest(&mut mcp, 700, json!({"seat": seat, "wait_ms": 10_000}));
    send_rest(&mut mcp, 701, json!({"wait_ms": 10_000}));
    assert_eq!(mcp.replies(), Vec::<Value>::new());
    mcp.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                     "params": {"requestId": 701, "reason": "the test"}}),
    );
    mcp.send(&json!({"jsonrpc": "2.0", "id": 702, "method": "tools/call",
                     "params": modern(json!({"name": "seat",
                                             "arguments": {"action": "close", "seat": seat}}))}));
    let replies = replies_to(&mut mcp, &[700, 702]);
    let (failed, closed) = (&replies[0], &replies[1]);
    assert_eq!(closed["result"]["isError"], json!(false), "{closed}");
    assert_eq!(failed["result"]["isError"], json!(true), "{failed}");
    let text = failed["result"]["content"][0]["text"]
        .as_str()
        .expect("a reason");
    assert!(text.contains("was closed"), "{text}");
    std::thread::sleep(Duration::from_millis(20));
    assert!(mcp.replies().iter().all(|reply| reply["id"] != json!(701)));

    for bad in [
        json!({"seat": seat}),
        json!({"wait_ms": 0}),
        json!({"wait_ms": 60_000}),
        json!({"wait": 5}),
    ] {
        let refused = mcp.call("rest", bad.clone());
        assert_eq!(refused["isError"], json!(true), "{bad}: {refused}");
    }

    // What they reserve, 1 MiB each, fills the 32 MiB that may be before 64 wait: those past
    // it are refused, and the next `rest` or `windows` too.
    let seat = small_seat(&mut mcp);
    for id in 0..yuna::mcp::MAX_WAITING_CALLS as u64 {
        send_rest(
            &mut mcp,
            1000 + id,
            json!({"seat": seat, "wait_ms": 10_000}),
        );
    }
    let past = mcp.replies();
    assert_eq!(
        yuna::mcp::MAX_WAITING_CALLS - past.len(),
        31,
        "{past:.300?}"
    );
    for reply in &past {
        assert_eq!(reply["result"]["isError"], json!(true), "{reply}");
        let reason = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert!(
            reason.contains(&format!("past the {} ", yuna::mcp::MAX_PROMISED))
                && reason.contains(" by 31 calls that wait and 0 by 0 answers not read yet"),
            "{reason}"
        );
    }
    let refused = mcp.call("rest", json!({"wait_ms": 10_000}));
    assert_eq!(refused["isError"], json!(true), "{refused}");
    let refused = mcp.call(
        "windows",
        json!({"seat": seat, "app_id": "none", "wait_ms": 10_000}),
    );
    assert_eq!(refused["isError"], json!(true), "{refused}");
}

/// A refresh that a change of rate disarms before it runs takes its causes with it: the frame
/// the change draws is the change's, not the commit's, whose client is named for no draw.
#[test]
fn a_refresh_disarmed_by_a_change_of_rate_takes_its_causes_with_it() {
    use yuna::OutputMode;
    use yuna::rest::Cause;
    let mut compositor = crate::manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let window = client.open_window(&mut compositor);
    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    client.commit(window);
    client.roundtrip(&mut compositor);
    crate::run_armed_deadlines(&mut compositor);
    assert_eq!(compositor.next_deadline(), None);
    let before = compositor.rest_counts();

    client.attach(window, crate::TILE.0, crate::TILE.1, crate::BLUE);
    client.commit(window);
    client.roundtrip(&mut compositor);
    assert!(
        compositor.next_deadline().is_some(),
        "the commit armed nothing"
    );
    let mode = OutputMode::new(3840, 2160, 120.0, 1.5).expect("a mode");
    compositor
        .configure_output(crate::OUTPUT, mode)
        .expect("the rate changes");
    crate::run_armed_deadlines(&mut compositor);
    let window_counts = compositor.rest_counts().since(&before);
    assert_eq!(window_counts.whole.frames, 1, "{window_counts:?}");
    assert_eq!(window_counts.whole.frames_by(Cause::OutputChange), 1);
    assert_eq!(
        window_counts.whole.frames_by(Cause::Commit),
        0,
        "{window_counts:?}"
    );
    let named = window_counts.clients.values().next().expect("the client");
    assert_eq!((named.tally.commits, named.tally.draws), (1, 0));
}

/// A window's first buffer, which opens it, is its client's commit among the causes of the frame
/// that first shows it, not a change of the layout; the client is named for that draw
/// (ADR-0155).
#[test]
fn a_windows_first_buffer_is_its_clients_commit() {
    use yuna::rest::Cause;
    let mut compositor = crate::manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let window = client.open_window(&mut compositor);
    crate::run_armed_deadlines(&mut compositor);
    let before = compositor.rest_counts();

    client.ack(window);
    client.attach(window, crate::TILE.0, crate::TILE.1, RED);
    client.commit(window);
    client.roundtrip(&mut compositor);
    crate::run_armed_deadlines(&mut compositor);
    let counts = compositor.rest_counts().since(&before);
    assert_eq!(counts.whole.frames_by(Cause::Commit), 1, "{counts:?}");
    assert_eq!(counts.whole.frames_by(Cause::LayoutChange), 0, "{counts:?}");
    let named = counts.clients.values().next().expect("the client");
    assert_eq!((named.tally.commits, named.tally.draws), (1, 1));
}

/// Two clients' windows side by side: one draws a new buffer, the other asks only for a frame
/// callback. The frame drawn names the first's commit alone; the second is called back, but its
/// commit, which brought nothing new, is no cause of what the frame shows (ADR-0155).
#[test]
fn a_commit_that_brought_nothing_new_is_no_cause_of_the_frame() {
    use yuna::rest::Cause;
    let mut compositor = crate::manual_compositor();
    let mut drawing = Client::connect(&mut compositor);
    let mut asking = Client::connect(&mut compositor);
    let d = crate::open_and_commit(&mut compositor, &mut drawing, RED);
    let a = crate::open_and_commit(&mut compositor, &mut asking, crate::BLUE);
    crate::run_armed_deadlines(&mut compositor);
    drawing.roundtrip(&mut compositor);
    asking.roundtrip(&mut compositor);
    assert_eq!(compositor.next_deadline(), None);
    let before = compositor.rest_counts();
    let called_back = asking.window(a).frames.len();

    drawing.attach(d, crate::TILE.0, crate::TILE.1, crate::BLUE);
    drawing.commit(d);
    drawing.roundtrip(&mut compositor);
    asking.request_frame(a);
    asking.commit(a);
    asking.roundtrip(&mut compositor);
    crate::run_armed_deadlines(&mut compositor);
    asking.roundtrip(&mut compositor);
    assert_eq!(asking.window(a).frames.len(), called_back + 1);
    let counts = compositor.rest_counts().since(&before);
    assert_eq!(counts.whole.frames, 1, "{counts:?}");
    assert_eq!(counts.whole.frames_by(Cause::Commit), 1, "{counts:?}");
    let tallies: Vec<(u64, u64)> = counts
        .clients
        .values()
        .map(|client| (client.tally.commits, client.tally.draws))
        .collect();
    assert_eq!(tallies, vec![(1, 1), (1, 0)], "{counts:?}");
}
