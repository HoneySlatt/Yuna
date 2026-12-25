//! The test seams WLCS's shim drives Yuna through (ADR-0149): a waker another thread wakes the
//! loop with, a client's key that finds its windows by their surfaces, a seat whose windows open
//! floating, the placement of a floating window, and a key pressed by its code; and, on such a seat, the size the command
//! `SetFloatingSize` gives a floating window (ADR-0183).
//!
//! The stories run on the manual clock, the owner's default output first: 2560 logical units
//! wide, so that an agent's output added after it starts at x = 2560.

use std::time::{Duration, Instant};

use wayland_client::Proxy;
use yuna::rest::Source;
use yuna::{Compositor, OutputMode, Waker};
use yuna_ipc::{Caller, Command, Refusal};
use yuna_types::{Rect, SeatId, WindowId};

use crate::client::Client;
use crate::input_client::InputClient;
use crate::{BLUE, RED, assert_rests, manual_compositor, run_armed_deadlines};

/// Where an agent's output starts: right of the owner's, 3840 pixels at scale 1.5.
const AGENT_OUTPUT_X: f64 = 2560.0;

/// A compositor with an agent's seat and its output, 1920 × 1080 at 60 Hz and scale 1, as the
/// shim runs, every deadline its start armed run.
fn with_agent_seat() -> (Compositor, SeatId) {
    let mut compositor = manual_compositor();
    let seat = compositor.add_seat().expect("a seat");
    let mode = OutputMode::new(1920, 1080, 60.0, 1.0).expect("a mode");
    compositor.add_output(seat, mode).expect("an output");
    run_armed_deadlines(&mut compositor);
    (compositor, seat)
}

/// Maps `window` at `width` × `height`, its configure answered, and runs the refresh it arms.
fn map(compositor: &mut Compositor, client: &mut Client, window: usize, size: (i32, i32)) {
    client.ack(window);
    client.attach(window, size.0, size.1, RED);
    client.commit(window);
    client.roundtrip(compositor);
    run_armed_deadlines(compositor);
    client.roundtrip(compositor);
}

/// The place of `window`, as last arranged.
fn place(compositor: &Compositor, window: WindowId) -> Rect {
    compositor
        .windows()
        .into_iter()
        .find(|description| description.id == window)
        .and_then(|description| description.place)
        .expect("the window has a place")
}

fn sendable_and_cloneable<T: Send + Clone + 'static>(_: &T) {}

/// A waker sent to another thread wakes a round waiting there, which returns at once rather
/// than at its timeout, and the rest auditor names it; wakes given before a round count as one
/// round, whichever handle gave them, and the loop then rests.
#[test]
fn a_waker_on_another_thread_ends_a_waiting_round_and_is_named() {
    let mut compositor = manual_compositor();
    run_armed_deadlines(&mut compositor);
    let waker = compositor.waker("a-test-thread").expect("a waker");
    sendable_and_cloneable(&waker);
    let before = compositor.rest_counts();
    let sent: Waker = waker.clone();
    let started = Instant::now();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        sent.wake();
    });
    // A long timeout rather than none, so that a waker that wakes nothing fails the story
    // rather than hang it.
    compositor
        .dispatch(Some(Duration::from_secs(30)))
        .expect("a round");
    let waited = started.elapsed();
    thread.join().expect("the waking thread ends");
    assert!(
        waited >= Duration::from_millis(100) && waited < Duration::from_secs(10),
        "the round waited {waited:?}"
    );
    let woke = compositor.rest_counts().since(&before);
    assert_eq!(woke.woke, 1);
    assert_eq!(woke.whole.wakes_by(Source::Waker), 1);
    // Named by the task that holds the handle (ADR-0155).
    assert_eq!(woke.wakers.get("a-test-thread"), Some(&1));
    assert_eq!(Source::Waker.name(), "waker");
    assert!(!Source::Waker.serves_a_seat());

    let second = compositor.waker("a-test-thread").expect("a second handle");
    let before = compositor.rest_counts();
    waker.wake();
    second.wake();
    compositor.dispatch(Some(Duration::ZERO)).expect("a round");
    compositor.dispatch(Some(Duration::ZERO)).expect("a round");
    let woke = compositor.rest_counts().since(&before);
    assert_eq!((woke.woke, woke.whole.wakes_by(Source::Waker)), (1, 1));

    // Another task's handle wakes through a source of its own, named apart.
    let other = compositor
        .waker("another-thread")
        .expect("another task's handle");
    let before = compositor.rest_counts();
    other.wake();
    compositor.dispatch(Some(Duration::ZERO)).expect("a round");
    let woke = compositor.rest_counts().since(&before);
    assert_eq!(woke.wakers.get("another-thread"), Some(&1));
    assert_eq!(woke.wakers.get("a-test-thread"), Some(&0));
    assert_rests(&mut compositor);
}

/// A client's key finds the window of its toplevel's surface once it is mapped, and nothing
/// for another client, an unknown id, an object that is no surface, or a client gone.
#[test]
fn a_clients_key_finds_its_window_by_its_surface_and_nothing_else() {
    let (mut compositor, seat) = with_agent_seat();
    let (key, mut client) = Client::connect_keyed(&mut compositor, seat);
    let (other_key, mut other) = Client::connect_keyed(&mut compositor, seat);
    let w = client.open_window(&mut compositor);
    let surface = client.window(w).surface.id().protocol_id();
    assert_eq!(
        compositor.window_of_surface(&key, surface),
        None,
        "not mapped yet"
    );

    map(&mut compositor, &mut client, w, (300, 200));
    let window = compositor.windows()[0].id;
    assert_eq!(compositor.window_of_surface(&key, surface), Some(window));
    assert_eq!(compositor.window_of_surface(&other_key, surface), None);
    assert_eq!(compositor.window_of_surface(&key, 100_000), None);
    // Object 1 is the client's `wl_display`.
    assert_eq!(compositor.window_of_surface(&key, 1), None);

    drop(client);
    other.roundtrip(&mut compositor);
    assert_eq!(compositor.windows(), Vec::new());
    assert_eq!(compositor.window_of_surface(&key, surface), None);
}

/// A seat set to open windows floating opens its clients' new windows floating, asked 0 × 0,
/// centred on its output at the size their client commits, which they follow at each commit,
/// their corner kept. Set back, the seat's new windows tile. An unknown seat is refused.
#[test]
fn a_floating_seats_windows_open_floating_at_their_clients_size() {
    let (mut compositor, seat) = with_agent_seat();
    compositor
        .set_seat_opens_floating(seat, true)
        .expect("the seat opens windows floating");
    let mut client = Client::connect_to(&mut compositor, seat);
    let w = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, w, (300, 200));
    let description = compositor.windows()[0].clone();
    assert!(description.floating);
    let x = AGENT_OUTPUT_X + (1920.0 - 300.0) / 2.0;
    let y = (1080.0 - 200.0) / 2.0;
    assert_eq!(description.place, Some(Rect::new(x, y, 300.0, 200.0)));

    client.attach(w, 400, 250, BLUE);
    client.commit(w);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert_eq!(
        place(&compositor, description.id),
        Rect::new(x, y, 400.0, 250.0)
    );
    let sizes: Vec<(i32, i32)> = client
        .window(w)
        .configures
        .iter()
        .map(|configure| (configure.width, configure.height))
        .collect();
    assert!(!sizes.is_empty());
    assert!(
        sizes.iter().all(|&size| size == (0, 0)),
        "a floating window chooses its size: {sizes:?}"
    );

    compositor
        .set_seat_opens_floating(seat, false)
        .expect("the seat tiles again");
    let tiled = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, tiled, (300, 200));
    let windows = compositor.windows();
    assert_eq!(windows.len(), 2);
    assert!(windows[0].floating, "a window open stays as it is");
    assert!(!windows[1].floating);

    let unknown = SeatId(99);
    assert_eq!(
        compositor.set_seat_opens_floating(unknown, true),
        Err(Refusal::UnknownSeat(unknown))
    );
}

/// SlimeEngine's `oversize` check, ADR-0169's story: on a seat that opens windows floating, as
/// `yuna --headless --agent-seat --floating` sets its seat, a window of 8,692 × 64 logical units,
/// wider than its output, opens at that size, asked 0 × 0; on the same seat set back, it tiles,
/// asked its column's size.
#[test]
fn an_oversized_window_opens_at_its_size_on_a_floating_seat_and_tiles_without() {
    let (mut compositor, seat) = with_agent_seat();
    compositor
        .set_seat_opens_floating(seat, true)
        .expect("the seat opens windows floating");
    let mut client = Client::connect_to(&mut compositor, seat);
    let w = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, w, (8_692, 64));
    let description = compositor.windows()[0].clone();
    assert!(description.floating);
    let place = place(&compositor, description.id);
    assert_eq!((place.w, place.h), (8_692.0, 64.0), "at its own size");
    let told = client.window(w).configures.last().expect("a configure");
    assert_eq!((told.width, told.height), (0, 0), "it chooses its size");

    compositor
        .set_seat_opens_floating(seat, false)
        .expect("the seat tiles again");
    let tiled = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, tiled, (8_692, 64));
    let description = compositor.windows()[1].clone();
    assert!(!description.floating);
    let told = client.window(tiled).configures.last().expect("a configure");
    assert!(
        told.width > 0 && told.width < 1_920,
        "asked its column's width, not its own: {told:?}"
    );
}

/// Placing a floating window moves it there on its output, its size kept, with no configure;
/// a place far off keeps a quarter of it on the output, as for any floating window. A tiled
/// window, an unknown one and a place that is no number are refused, nothing changed.
#[test]
fn a_floating_window_placed_moves_with_no_configure() {
    let (mut compositor, seat) = with_agent_seat();
    compositor
        .set_seat_opens_floating(seat, true)
        .expect("the seat opens windows floating");
    let mut client = Client::connect_to(&mut compositor, seat);
    let w = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, w, (300, 200));
    let window = compositor.windows()[0].id;
    let configures = compositor.counters().configures;
    let told = client.window(w).configures.len();

    compositor
        .place_window(window, 100.0, 50.0)
        .expect("the window is placed");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let placed = Rect::new(AGENT_OUTPUT_X + 100.0, 50.0, 300.0, 200.0);
    assert_eq!(place(&compositor, window), placed);
    let drawn = compositor.windows()[0].rect;
    assert_eq!(
        drawn,
        Some(placed),
        "drawn where it was placed, without motion"
    );
    assert_eq!(compositor.counters().configures, configures);
    assert_eq!(client.window(w).configures.len(), told);

    // A quarter of 300, 75 units, stays on the output.
    compositor
        .place_window(window, -10_000.0, 0.0)
        .expect("the window is placed");
    run_armed_deadlines(&mut compositor);
    let fitted = Rect::new(AGENT_OUTPUT_X - 225.0, 0.0, 300.0, 200.0);
    assert_eq!(place(&compositor, window), fitted);

    let mut owner = Client::connect(&mut compositor);
    let t = owner.open_window(&mut compositor);
    map(&mut compositor, &mut owner, t, (300, 200));
    let tiled = compositor.windows()[1].id;
    assert!(!compositor.windows()[1].floating);
    let tiled_place = place(&compositor, tiled);
    assert_eq!(
        compositor.place_window(tiled, 10.0, 10.0),
        Err(Refusal::WindowTiled)
    );
    let unknown = WindowId(99);
    assert_eq!(
        compositor.place_window(unknown, 10.0, 10.0),
        Err(Refusal::UnknownWindow(unknown))
    );
    assert_eq!(
        compositor.place_window(window, f64::NAN, 10.0),
        Err(Refusal::InvalidValue)
    );
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    owner.roundtrip(&mut compositor);
    assert_eq!(place(&compositor, window), fitted);
    assert_eq!(place(&compositor, tiled), tiled_place);
    assert_rests(&mut compositor);
}

/// The sizes of the configures `window` received, from its configure number `since` on.
fn sizes_since(client: &Client, window: usize, since: usize) -> Vec<(i32, i32)> {
    client.window(window).configures[since..]
        .iter()
        .map(|configure| (configure.width, configure.height))
        .collect()
}

/// SlimeEngine's `resized` check, ADR-0183's story: on a seat that opens windows floating, a
/// window opened at 320 × 240 is given 640 × 480 by `SetFloatingSize`. Its client gets one
/// configure of 640 × 480; once it answers, the window is 640 × 480 from the same corner and is
/// asked 0 × 0 again, so that the size reached exactly one configure. A size its client then
/// chooses on its own, 500 × 400, is the window's, with no configure.
#[test]
fn a_floating_window_given_a_size_is_asked_it_once_then_follows_its_client() {
    let (mut compositor, seat) = with_agent_seat();
    compositor
        .set_seat_opens_floating(seat, true)
        .expect("the seat opens windows floating");
    let mut client = Client::connect_to(&mut compositor, seat);
    let w = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, w, (320, 240));
    let window = compositor.windows()[0].id;
    let x = AGENT_OUTPUT_X + (1920.0 - 320.0) / 2.0;
    let y = (1080.0 - 240.0) / 2.0;
    assert_eq!(place(&compositor, window), Rect::new(x, y, 320.0, 240.0));
    let told = client.window(w).configures.len();

    compositor
        .command(
            Caller::on_seat(seat),
            Command::SetFloatingSize {
                window: Some(window),
                width: 640,
                height: 480,
            },
        )
        .expect("the window is given a size");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert_eq!(sizes_since(&client, w, told), vec![(640, 480)]);

    // It answers: acknowledges the configure and commits 640 × 480.
    map(&mut compositor, &mut client, w, (640, 480));
    let resized = Rect::new(x, y, 640.0, 480.0);
    let described = compositor.windows()[0].clone();
    assert_eq!(
        (described.place, described.rect),
        (Some(resized), Some(resized))
    );
    assert!(described.floating);
    assert_eq!(
        sizes_since(&client, w, told),
        vec![(640, 480), (0, 0)],
        "the size asked once, then its client chooses again"
    );

    // It chooses 500 × 400 on its own: the window follows, from its corner, with no configure.
    let configures = compositor.counters().configures;
    map(&mut compositor, &mut client, w, (500, 400));
    assert_eq!(place(&compositor, window), Rect::new(x, y, 500.0, 400.0));
    assert_eq!(compositor.counters().configures, configures);
    assert_eq!(sizes_since(&client, w, told), vec![(640, 480), (0, 0)]);
    assert_rests(&mut compositor);
}

/// A window given the size it is asked already, its minimum and maximum both 640 × 480, is told
/// it in a configure all the same: the commit that answers it ends the ask, though its size does
/// not change, and the window is placed at the size it commits. Told nothing, its client would
/// have nothing to answer, and the window would await a commit for ever.
#[test]
fn a_floating_window_given_the_size_it_is_asked_already_is_told_it_and_its_answer_ends_the_ask() {
    let (mut compositor, seat) = with_agent_seat();
    let mut client = Client::connect_to(&mut compositor, seat);
    let w = client.create_window();
    client.set_min_size(w, 640, 480);
    client.set_max_size(w, 640, 480);
    client.commit(w);
    client.roundtrip(&mut compositor);
    map(&mut compositor, &mut client, w, (640, 480));
    let described = compositor.windows()[0].clone();
    let window = described.id;
    assert!(described.floating, "a window of a fixed size floats");
    let at = Rect::new(
        AGENT_OUTPUT_X + (1920.0 - 640.0) / 2.0,
        (1080.0 - 480.0) / 2.0,
        640.0,
        480.0,
    );
    assert_eq!(place(&compositor, window), at);
    let told = client.window(w).configures.len();
    assert_eq!(sizes_since(&client, w, told - 1), vec![(640, 480)]);

    compositor
        .command(
            Caller::on_seat(seat),
            Command::SetFloatingSize {
                window: Some(window),
                width: 640,
                height: 480,
            },
        )
        .expect("the window is given a size");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(compositor.layout().awaits_commit(window));

    // Its client answers as a client does: it acknowledges the newest configure, if one came,
    // and commits its size, the same as before.
    if client.window(w).configures.len() > told {
        client.ack(w);
    }
    client.attach(w, 640, 480, RED);
    client.commit(w);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(
        !compositor.layout().awaits_commit(window),
        "its answer ends the ask"
    );
    assert_eq!(
        sizes_since(&client, w, told),
        vec![(640, 480)],
        "told the size once"
    );
    assert_eq!(
        place(&compositor, window),
        at,
        "placed at what it committed"
    );
    assert_rests(&mut compositor);
}

/// `SetFloatingSize` with no window sizes the window the seat focuses. It is refused, arming
/// nothing, for no focused window, a tiled one, a minimised one, a side of 0 or above the
/// layout's bound, and a window the seat does not hold.
#[test]
fn a_size_given_with_no_window_sizes_the_focused_one_and_refusals_arm_nothing() {
    let (mut compositor, seat) = with_agent_seat();
    let caller = Caller::on_seat(seat);
    let sized = |window: Option<WindowId>, width: u32, height: u32| Command::SetFloatingSize {
        window,
        width,
        height,
    };
    assert_eq!(
        compositor.command(caller, sized(None, 640, 480)),
        Err(Refusal::NoFocusedWindow)
    );
    assert_eq!(compositor.next_deadline(), None);

    compositor
        .set_seat_opens_floating(seat, true)
        .expect("the seat opens windows floating");
    let mut client = Client::connect_to(&mut compositor, seat);
    let floating = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, floating, (320, 240));
    compositor
        .set_seat_opens_floating(seat, false)
        .expect("the seat tiles again");
    let tiled = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, tiled, (300, 200));
    let windows = compositor.windows();
    let (floating_id, tiled_id) = (windows[0].id, windows[1].id);
    assert_eq!(compositor.layout().focused(seat), Some(tiled_id));
    assert_eq!(compositor.next_deadline(), None);

    let unknown = WindowId(99);
    for (command, refusal) in [
        (sized(None, 640, 480), Refusal::WindowTiled),
        (sized(Some(tiled_id), 640, 480), Refusal::WindowTiled),
        (sized(Some(floating_id), 0, 480), Refusal::InvalidValue),
        (sized(Some(floating_id), 640, 0), Refusal::InvalidValue),
        (
            sized(Some(floating_id), 100_001, 480),
            Refusal::InvalidValue,
        ),
        (
            sized(Some(floating_id), 640, u32::MAX),
            Refusal::InvalidValue,
        ),
        (
            sized(Some(unknown), 640, 480),
            Refusal::WindowNotOnSeat(unknown, seat),
        ),
    ] {
        assert_eq!(
            compositor.command(caller, command.clone()),
            Err(refusal),
            "{command:?}"
        );
        assert_eq!(compositor.next_deadline(), None, "{command:?} arms nothing");
    }

    client.set_minimized(floating);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    assert_eq!(
        compositor.command(caller, sized(Some(floating_id), 640, 480)),
        Err(Refusal::WindowMinimised)
    );
    assert_eq!(compositor.next_deadline(), None, "a refusal arms nothing");

    compositor
        .command(caller, Command::FocusWindow(floating_id))
        .expect("the window comes back, focused");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let told = client.window(floating).configures.len();
    compositor
        .command(caller, sized(None, 640, 480))
        .expect("the focused window is given a size");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert_eq!(sizes_since(&client, floating, told), vec![(640, 480)]);
}

/// A key is pressed by Linux's code, not by what it types, and is the key of that name; a code no
/// key has, or past any key's, and a key pressed twice or released unheld, are refused.
#[test]
fn a_key_is_pressed_by_its_code() {
    let (mut compositor, seat) = with_agent_seat();
    let mut program = InputClient::connect(&mut compositor, seat, "agent-2");
    let window = program.client.open_window(&mut compositor);
    map(&mut compositor, &mut program.client, window, (400, 300));
    const KEY_A: u32 = 30;
    compositor.key_code(seat, KEY_A, true).expect("a press");
    compositor
        .key_code(seat, KEY_A, true)
        .expect_err("held already");
    // The key is the one its name gives.
    compositor.key(seat, "a", false).expect("a release");
    compositor
        .key_code(seat, KEY_A, false)
        .expect_err("not held");
    for code in [0x2FF, u32::MAX] {
        compositor
            .key_code(seat, code, true)
            .expect_err("no such key");
    }
    program.roundtrip(&mut compositor);
    assert_eq!(program.state.typed, "a");
}
