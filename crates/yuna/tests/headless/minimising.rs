//! Minimising an `xdg_toplevel`
//! ([ADR-0168](../../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)):
//! a window that asks `set_minimized`, or that the command `Minimise` names, leaves the layout,
//! is told it is suspended, and gets nothing after that, not even a hidden window's frame
//! callback a second; activation and `FocusWindow` bring it back to its place.

use std::time::Duration;

use yuna::{Compositor, OWNER_SEAT, OutputMode, WindowDescription};
use yuna_ipc::{Caller, Command, Done, Refusal};
use yuna_types::{SeatId, WindowId};

use crate::client::{Client, State};
use crate::{
    BLUE, RED, TILE, advance_to, boundary, manual_compositor, open_and_commit, run_armed_deadlines,
    tiled_and,
};

/// A compositor with an agent's seat, its one output 1920 × 1080 at 60 Hz and scale 1, at rest.
fn with_agent_seat() -> (Compositor, SeatId) {
    let mut compositor = manual_compositor();
    let seat = compositor.add_seat().expect("a seat");
    let mode = OutputMode::new(1920, 1080, 60.0, 1.0).expect("a mode");
    compositor.add_output(seat, mode).expect("an output");
    run_armed_deadlines(&mut compositor);
    (compositor, seat)
}

/// Maps `window` at the size it was asked, its configure answered, and runs the refresh it arms.
fn map(compositor: &mut Compositor, client: &mut Client, window: usize) {
    client.ack(window);
    let asked = client
        .window(window)
        .configures
        .last()
        .expect("a configure");
    let (width, height) = (asked.width, asked.height);
    client.attach(window, width, height, RED);
    client.commit(window);
    client.roundtrip(compositor);
    run_armed_deadlines(compositor);
    client.roundtrip(compositor);
}

/// Runs the deadlines due within the next 50 ms, the refresh and the presentation an arrangement
/// arms: never the hidden windows' deadline, a second away, which the story must see unarmed.
fn run_refresh(compositor: &mut Compositor) {
    let until = compositor.now() + Duration::from_millis(50);
    while let Some(at) = compositor.next_deadline().filter(|&at| at <= until) {
        compositor
            .advance(at.saturating_sub(compositor.now()))
            .expect("the manual clock moves");
    }
}

/// How `window` is described now.
fn described(compositor: &Compositor, window: WindowId) -> WindowDescription {
    compositor
        .windows()
        .into_iter()
        .find(|description| description.id == window)
        .expect("the window is described")
}

/// What a client's window received, to compare before and after: its frame callbacks, its
/// configures, its presentation feedback, and the outputs it entered.
fn received(client: &Client, window: usize) -> (usize, usize, usize, Vec<u32>) {
    let window = client.window(window);
    (
        window.frames.len(),
        window.configures.len(),
        window.feedback.len(),
        window.on_outputs.clone(),
    )
}

/// The milestone's story: on an agent's seat, a game that minimises itself while it draws, and
/// asks a frame callback again as it blocks, gets nothing for 10 s of clock: no frame callback,
/// no configure, no feedback, no output change, and Yuna wakes for nothing and arms nothing.
/// `FocusWindow` then brings it back in its place, told it is activated and no longer suspended,
/// and its frame callbacks come again.
#[test]
fn a_window_minimised_on_an_agents_seat_gets_nothing_for_ten_seconds_then_comes_back_in_its_place()
{
    let (mut compositor, seat) = with_agent_seat();
    let caller = Caller::on_seat(seat);
    let mut client = Client::connect_to(&mut compositor, seat);
    let neighbour = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, neighbour);
    let game = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, game);
    let windows = compositor.windows();
    let (neighbour_id, game_id) = (windows[0].id, windows[1].id);
    let place = described(&compositor, game_id).place;
    assert!(place.is_some());
    let size = {
        let last = client.window(game).configures.last().expect("a configure");
        (last.width, last.height)
    };

    // It draws, a frame callback with each commit, and minimises itself.
    client.request_frame(game);
    client.commit(game);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(!client.window(game).frames.is_empty(), "it was drawing");
    client.request_frame(game);
    client.commit(game);
    client.set_minimized(game);
    client.roundtrip(&mut compositor);
    run_refresh(&mut compositor);
    client.roundtrip(&mut compositor);

    let told = client.window(game).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Suspended]));
    let description = described(&compositor, game_id);
    assert!(description.minimised);
    assert_eq!((description.output, description.place), (None, None));
    assert_eq!(compositor.layout().focused(seat), Some(neighbour_id));

    // As it blocks, it asks a frame callback and feedback once more: the feedback is discarded
    // at once, an answer to its own commit; nothing comes after.
    client.request_frame(game);
    client.request_feedback(game);
    client.commit(game);
    client.roundtrip(&mut compositor);
    assert_eq!(
        client.window(game).feedback.last(),
        Some(&crate::client::Feedback::Discarded)
    );
    let before = received(&client, game);
    let counters = compositor.counters();
    assert_eq!(compositor.next_deadline(), None, "nothing is armed for it");

    compositor
        .advance(Duration::from_secs(10))
        .expect("the manual clock moves");
    // Read before the client's roundtrip, which wakes Yuna.
    let after = compositor.counters();
    client.roundtrip(&mut compositor);
    assert_eq!(received(&client, game), before, "it got nothing in 10 s");
    assert_eq!(after.frame_callbacks, counters.frame_callbacks);
    assert_eq!(after.configures, counters.configures);
    assert_eq!(after.frames_drawn, counters.frames_drawn);
    assert_eq!(after.wakeups, counters.wakeups);
    assert_eq!(compositor.next_deadline(), None);

    compositor
        .command(caller, Command::FocusWindow(game_id))
        .expect("the window comes back");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let told = client.window(game).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Activated]));
    assert_eq!((told.width, told.height), size, "at its size");
    let description = described(&compositor, game_id);
    assert!(!description.minimised);
    assert_eq!(description.place, place, "in its place");
    assert!(description.focused);
    assert!(
        client.window(game).frames.len() > before.0,
        "its frame callbacks come again"
    );
}

/// On the owner's seat, a window minimised comes back when its client activates it with a valid
/// token, asked by the focused window with its keyboard `enter` serial: told it is no longer
/// suspended, activated, at its tile again.
#[test]
fn a_minimised_window_comes_back_by_activation() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let a = open_and_commit(&mut compositor, &mut client, RED);
    let b = open_and_commit(&mut compositor, &mut client, BLUE);
    advance_to(&mut compositor, &mut client, boundary(start, 1));
    client.bind_keyboard(&mut compositor);
    let place = described(&compositor, WindowId(1)).place;

    client.set_minimized(a);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client, boundary(start, 2));
    let told = client.window(a).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Suspended]));
    assert!(described(&compositor, WindowId(1)).minimised);
    assert_eq!(compositor.layout().focused(OWNER_SEAT), Some(WindowId(2)));

    let token = client.request_token(&mut compositor, Some(client.enter_serial()), Some(b));
    client.activate(&token, a);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client, boundary(start, 3));
    let told = client.window(a).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Activated]));
    assert_eq!((told.width, told.height), TILE);
    let description = described(&compositor, WindowId(1));
    assert!(!description.minimised);
    assert_eq!(description.place, place);
    assert_eq!(compositor.layout().focused(OWNER_SEAT), Some(WindowId(1)));
}

/// A window that asks to be minimised before it is mapped opens shown: xdg-shell owes no answer,
/// and Yuna minimises only a window the layout holds.
#[test]
fn a_window_minimised_before_it_is_mapped_opens_shown() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let w = client.open_window(&mut compositor);
    client.set_minimized(w);
    client.ack(w);
    client.attach(w, TILE.0, TILE.1, RED);
    client.commit(w);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client, boundary(start, 1));
    let description = described(&compositor, WindowId(1));
    assert!(!description.minimised);
    assert!(description.focused);
}

/// A minimised window asked to go fullscreen by its client is answered at once with the
/// configure it has: the layout refuses to place a minimised window, and xdg-shell owes an
/// answer. It stays minimised.
#[test]
fn a_minimised_window_asking_fullscreen_is_answered_and_stays_minimised() {
    let mut compositor = manual_compositor();
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let w = open_and_commit(&mut compositor, &mut client, RED);
    advance_to(&mut compositor, &mut client, boundary(start, 1));
    client.set_minimized(w);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client, boundary(start, 2));
    let configures = client.window(w).configures.len();

    client.set_fullscreen(w, true);
    client.roundtrip(&mut compositor);
    let window = client.window(w);
    assert_eq!(window.configures.len(), configures + 1, "answered at once");
    let told = window.configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Suspended]));
    assert!(described(&compositor, WindowId(1)).minimised);
}

/// With animations on, a window minimised while it draws is not drawn out by the motion: from
/// its minimising on it gets no frame callback, while the motion of its neighbour taking its
/// room runs and after it ends, and nothing stays armed.
#[test]
fn with_animations_a_minimised_window_is_not_called_back_while_the_others_move() {
    let mut compositor = Compositor::new(yuna::Config {
        clock: yuna::ClockMode::Manual,
        listen: false,
        animations: crate::motion::animations(),
        ..yuna::Config::default()
    })
    .expect("the compositor starts");
    let mut client = Client::connect(&mut compositor);
    let a = open_and_commit(&mut compositor, &mut client, RED);
    let b = open_and_commit(&mut compositor, &mut client, BLUE);
    let start = compositor.now();
    let mut now = start;
    while now < start + Duration::from_secs(2) {
        now += Duration::from_millis(5);
        advance_to(&mut compositor, &mut client, now);
    }
    assert!(!client.window(b).frames.is_empty(), "it was drawn");

    client.request_frame(b);
    client.commit(b);
    client.set_minimized(b);
    client.roundtrip(&mut compositor);
    let frames = client.window(b).frames.len();
    let neighbour_frames = client.window(a).frames.len();
    while now < start + Duration::from_secs(4) {
        now += Duration::from_millis(5);
        advance_to(&mut compositor, &mut client, now);
        if client.window(a).frames.len() > neighbour_frames {
            client.request_frame(a);
            client.commit(a);
            client.roundtrip(&mut compositor);
        }
    }
    assert_eq!(
        client.window(b).frames.len(),
        frames,
        "no callback once minimised"
    );
    let told = client.window(b).configures.last().expect("a configure");
    assert!(told.states.contains(&State::Suspended));
    assert!(described(&compositor, WindowId(2)).minimised);
    assert_eq!(compositor.next_deadline(), None, "nothing armed at the end");
}

/// The story above with the command in place of the client's request: on an agent's seat, a game
/// that `Minimise` names while it draws gets nothing for 10 s of clock, as one that minimised
/// itself, and `FocusWindow` brings it back in its place
/// ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
#[test]
fn a_window_minimised_by_the_command_gets_nothing_for_ten_seconds_then_comes_back_in_its_place() {
    let (mut compositor, seat) = with_agent_seat();
    let caller = Caller::on_seat(seat);
    let mut client = Client::connect_to(&mut compositor, seat);
    let neighbour = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, neighbour);
    let game = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, game);
    let windows = compositor.windows();
    let (neighbour_id, game_id) = (windows[0].id, windows[1].id);
    let place = described(&compositor, game_id).place;
    assert!(place.is_some());
    let size = {
        let last = client.window(game).configures.last().expect("a configure");
        (last.width, last.height)
    };

    // It draws, a frame callback with each commit, and the command minimises it.
    client.request_frame(game);
    client.commit(game);
    client.roundtrip(&mut compositor);
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(!client.window(game).frames.is_empty(), "it was drawing");
    client.request_frame(game);
    client.commit(game);
    client.roundtrip(&mut compositor);
    compositor
        .command(caller, Command::Minimise(Some(game_id)))
        .expect("the window is minimised");
    run_refresh(&mut compositor);
    client.roundtrip(&mut compositor);

    let told = client.window(game).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Suspended]));
    let description = described(&compositor, game_id);
    assert!(description.minimised);
    assert_eq!((description.output, description.place), (None, None));
    assert_eq!(compositor.layout().focused(seat), Some(neighbour_id));

    // As it blocks, it asks a frame callback and feedback once more: nothing comes after.
    client.request_frame(game);
    client.request_feedback(game);
    client.commit(game);
    client.roundtrip(&mut compositor);
    let before = received(&client, game);
    let counters = compositor.counters();
    assert_eq!(compositor.next_deadline(), None, "nothing is armed for it");

    compositor
        .advance(Duration::from_secs(10))
        .expect("the manual clock moves");
    // Read before the client's roundtrip, which wakes Yuna.
    let after = compositor.counters();
    client.roundtrip(&mut compositor);
    assert_eq!(received(&client, game), before, "it got nothing in 10 s");
    assert_eq!(after.frame_callbacks, counters.frame_callbacks);
    assert_eq!(after.configures, counters.configures);
    assert_eq!(after.frames_drawn, counters.frames_drawn);
    assert_eq!(after.wakeups, counters.wakeups);
    assert_eq!(compositor.next_deadline(), None);

    compositor
        .command(caller, Command::FocusWindow(game_id))
        .expect("the window comes back");
    run_armed_deadlines(&mut compositor);
    client.roundtrip(&mut compositor);
    let told = client.window(game).configures.last().expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Activated]));
    assert_eq!((told.width, told.height), size, "at its size");
    let description = described(&compositor, game_id);
    assert!(!description.minimised);
    assert_eq!(description.place, place, "in its place");
    assert!(description.focused);
    assert!(
        client.window(game).frames.len() > before.0,
        "its frame callbacks come again"
    );
}

/// `Minimise` with no window minimises the window the seat focuses. A window minimised already
/// is left as it is, the command answered as done, and nothing armed. It is refused, arming
/// nothing, when the seat focuses no window, and for a window the seat does not hold: another
/// seat's or none.
#[test]
fn minimise_with_no_window_minimises_the_focused_one_and_refusals_arm_nothing() {
    let (mut compositor, seat) = with_agent_seat();
    let caller = Caller::on_seat(seat);
    assert_eq!(
        compositor.command(caller, Command::Minimise(None)),
        Err(Refusal::NoFocusedWindow)
    );
    assert_eq!(compositor.next_deadline(), None);

    let mut client = Client::connect_to(&mut compositor, seat);
    let first = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, first);
    let second = client.open_window(&mut compositor);
    map(&mut compositor, &mut client, second);
    let windows = compositor.windows();
    let (first_id, second_id) = (windows[0].id, windows[1].id);
    assert_eq!(compositor.layout().focused(seat), Some(second_id));

    compositor
        .command(caller, Command::Minimise(None))
        .expect("the focused window is minimised");
    run_refresh(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(compositor.layout().is_minimised(second_id));
    assert!(!compositor.layout().is_minimised(first_id));
    assert_eq!(compositor.layout().focused(seat), Some(first_id));
    let told = client
        .window(second)
        .configures
        .last()
        .expect("a configure");
    assert_eq!(told.states, tiled_and(&[State::Suspended]));
    assert_eq!(compositor.next_deadline(), None);

    let counters = compositor.counters();
    assert_eq!(
        compositor.command(caller, Command::Minimise(Some(second_id))),
        Ok(Done::Applied)
    );
    assert_eq!(compositor.next_deadline(), None, "minimised already");
    assert_eq!(compositor.counters().configures, counters.configures);

    let mut owners = Client::connect(&mut compositor);
    let owners_window = owners.open_window(&mut compositor);
    map(&mut compositor, &mut owners, owners_window);
    let owners_id = compositor
        .windows()
        .into_iter()
        .find(|description| description.seat == OWNER_SEAT)
        .expect("the owner's window")
        .id;
    let unknown = WindowId(99);
    for window in [owners_id, unknown] {
        assert_eq!(
            compositor.command(caller, Command::Minimise(Some(window))),
            Err(Refusal::WindowNotOnSeat(window, seat))
        );
        assert_eq!(
            compositor.next_deadline(),
            None,
            "{window:?}: nothing armed"
        );
    }
    assert!(!compositor.layout().is_minimised(owners_id));
}
