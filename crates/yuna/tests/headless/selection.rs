//! The clipboard, the primary selection and `ext-data-control-v1` between clients: stories with
//! exact figures, on the manual clock, each ending at rest.
//!
//! A client is told what the selections hold when it gets the keyboard focus: the clipboard
//! first, then the primary selection. Each client numbers the offers it is given from 0, in
//! order; a selection event names an offer by that number.

use std::time::Duration;

use yuna::{BUTTON_LEFT, Compositor};
use yuna_types::{SeatId, WindowId};

use crate::drags::open;
use crate::seats::{inside, settle, two_seats, windows_of};
use crate::selection_client::SelectionClient;
use crate::selection_client::SelectionEvent::{
    Clipboard, ControlClipboard, ControlPrimary, Primary,
};
use crate::virtual_input_client::VirtualDriver;
use crate::{
    BLUE, LEAD, OUTPUT, RED, advance_to, assert_rests, boundary, manual_compositor, millis,
    open_and_commit, run_armed_deadlines,
};

const TEXT: &str = "text/plain;charset=utf-8";
/// The seat's serials count up from 1 for the whole process: no test gets near this one.
const NEVER_SENT: u32 = u32::MAX;

/// Runs the deadlines still armed, the last frame of a story and its presentation, then checks
/// that Yuna rests.
fn settle_and_rest(compositor: &mut Compositor) {
    run_armed_deadlines(compositor);
    assert_rests(compositor);
}

/// Opens a window for `client` and moves the clock to `at`, a refresh boundary, where the window
/// maps and takes the focus; then the client reads what came.
fn open_with_focus(
    compositor: &mut Compositor,
    client: &mut SelectionClient,
    colour: u32,
    at: Duration,
) {
    open_and_commit(compositor, &mut client.client, colour);
    advance_to(compositor, &mut client.client, at);
    client.roundtrip(compositor);
}

/// Story 1: client A, which has the focus, sets the clipboard with the serial of its keyboard
/// `enter`. Client B's window opens and takes the focus: B is offered the clipboard and asks for
/// it into a pipe; A is sent that pipe, writes `Yuna` and closes it; B reads exactly `Yuna`.
#[test]
fn the_clipboard_follows_the_focus_from_one_client_to_another() {
    let mut compositor = manual_compositor();
    let mut a = SelectionClient::connect(&mut compositor);
    let mut b = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut a, RED, boundary(start, 1));
    assert_eq!(a.state.enters.len(), 1);
    assert_eq!(a.state.events, [Clipboard(None), Primary(None)]);

    let source = a.set_clipboard(&[TEXT], a.enter_serial());
    a.roundtrip(&mut compositor);
    // The client with the focus is offered its own selection.
    assert_eq!(a.state.events[2..], [Clipboard(Some(0))]);

    open_with_focus(&mut compositor, &mut b, BLUE, boundary(start, 2));
    assert_eq!(b.state.enters.len(), 1);
    assert_eq!(b.state.events, [Clipboard(Some(0)), Primary(None)]);
    assert_eq!(b.state.offers.len(), 1);
    assert_eq!(b.state.offers[0].mime_types, [TEXT]);

    let pipe = b.receive(0, TEXT);
    b.roundtrip(&mut compositor);
    a.roundtrip(&mut compositor);
    assert_eq!(a.source(source).asked, [TEXT]);
    a.answer(source, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");
    // A, without the focus now, is told nothing more; its source still holds the clipboard.
    assert_eq!(a.state.events.len(), 3);
    assert!(!a.source(source).cancelled);
    settle_and_rest(&mut compositor);
}

/// A client that lost the focus still reads the offer it was made, from the source it was made
/// for: a program that pastes while its window loses the focus pastes what it showed.
#[test]
fn an_offer_is_still_read_once_its_client_lost_the_focus() {
    let mut compositor = manual_compositor();
    let mut a = SelectionClient::connect(&mut compositor);
    let mut b = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut a, RED, boundary(start, 1));
    let source = a.set_clipboard(&[TEXT], a.enter_serial());
    a.roundtrip(&mut compositor);
    open_with_focus(&mut compositor, &mut b, BLUE, boundary(start, 2));

    let pipe = a.receive(0, TEXT);
    a.roundtrip(&mut compositor);
    a.answer(source, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");
}

/// Story 2: story 1 with the primary selection.
#[test]
fn the_primary_selection_follows_the_focus_from_one_client_to_another() {
    let mut compositor = manual_compositor();
    let mut a = SelectionClient::connect(&mut compositor);
    let mut b = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut a, RED, boundary(start, 1));

    let source = a.set_primary(&[TEXT], a.enter_serial());
    a.roundtrip(&mut compositor);
    assert_eq!(
        a.state.events,
        [Clipboard(None), Primary(None), Primary(Some(0))]
    );

    open_with_focus(&mut compositor, &mut b, BLUE, boundary(start, 2));
    assert_eq!(b.state.enters.len(), 1);
    assert_eq!(b.state.events, [Clipboard(None), Primary(Some(0))]);
    assert_eq!(b.state.offers[0].mime_types, [TEXT]);

    let pipe = b.receive(0, TEXT);
    b.roundtrip(&mut compositor);
    a.roundtrip(&mut compositor);
    assert_eq!(a.source(source).asked, [TEXT]);
    a.answer(source, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");
    assert_eq!(a.state.events.len(), 3);
    settle_and_rest(&mut compositor);
}

/// Story 3: a client without the focus sets the clipboard and the primary selection, with the
/// serial of the `enter` it got when it had the focus, which answers no action of the user's,
/// then with a serial the seat never sent. Each request is refused: the client with the focus and
/// the data-control client get no new event, and the sources are cancelled, never used.
#[test]
fn a_selection_from_a_client_without_the_focus_is_refused() {
    let mut compositor = manual_compositor();
    let mut focused = SelectionClient::connect(&mut compositor);
    let mut other = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    // The other client's window has the focus first; the focused client's then takes it.
    open_with_focus(&mut compositor, &mut other, BLUE, boundary(start, 1));
    open_with_focus(&mut compositor, &mut focused, RED, boundary(start, 2));
    other.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(other.state.enters.len(), 1);
    let serial_once_sent = other.enter_serial();

    let sources = [
        other.set_clipboard(&[TEXT], serial_once_sent),
        other.set_primary(&[TEXT], serial_once_sent),
        other.set_clipboard(&[TEXT], NEVER_SENT),
        other.set_primary(&[TEXT], NEVER_SENT),
    ];
    other.roundtrip(&mut compositor);
    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(focused.state.events, [Clipboard(None), Primary(None)]);
    assert!(focused.state.offers.is_empty());
    assert_eq!(
        manager.state.events,
        [ControlClipboard(None), ControlPrimary(None)]
    );
    assert_eq!(other.state.events, [Clipboard(None), Primary(None)]);
    for source in sources {
        let source = other.source(source);
        assert!(source.asked.is_empty());
        assert!(source.cancelled, "a refused client is told");
    }
    settle_and_rest(&mut compositor);
}

/// The client with the focus sets the clipboard naming a serial the seat never sent, and the
/// selection is taken: some programs copy with no action of the user's to name (ADR-0219).
#[test]
fn the_client_with_the_focus_copies_whatever_serial_it_names() {
    let mut compositor = manual_compositor();
    let mut focused = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut focused, RED, boundary(start, 1));

    focused.set_clipboard(&[TEXT], NEVER_SENT);
    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(
        focused.state.events,
        [Clipboard(None), Primary(None), Clipboard(Some(0))]
    );
    assert_eq!(
        manager.state.events,
        [
            ControlClipboard(None),
            ControlPrimary(None),
            ControlClipboard(Some(0))
        ]
    );
    settle_and_rest(&mut compositor);
}

/// Story 4: a data-control client with no window is offered the current clipboard as soon as
/// it binds its device, then each new one; it receives the data, and sets the clipboard itself,
/// which the client with the focus is then offered and can receive.
#[test]
fn a_data_control_client_reads_and_sets_the_clipboard_without_a_window() {
    let mut compositor = manual_compositor();
    let mut focused = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut focused, RED, boundary(start, 1));
    let first = focused.set_clipboard(&[TEXT], focused.enter_serial());
    focused.roundtrip(&mut compositor);

    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    assert_eq!(
        manager.state.events,
        [ControlClipboard(Some(0)), ControlPrimary(None)]
    );
    assert_eq!(manager.state.offers[0].mime_types, [TEXT]);

    let second = focused.set_clipboard(&[TEXT, "text/plain"], focused.enter_serial());
    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert!(focused.source(first).cancelled);
    assert_eq!(manager.state.events[2..], [ControlClipboard(Some(1))]);
    assert_eq!(manager.state.offers[1].mime_types, [TEXT, "text/plain"]);

    let pipe = manager.receive(1, "text/plain");
    manager.roundtrip(&mut compositor);
    focused.roundtrip(&mut compositor);
    assert_eq!(focused.source(second).asked, ["text/plain"]);
    focused.answer(second, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");

    let own = manager.control_set_clipboard(&["text/uri-list"]);
    manager.roundtrip(&mut compositor);
    focused.roundtrip(&mut compositor);
    assert!(focused.source(second).cancelled);
    assert_eq!(manager.state.events[3..], [ControlClipboard(Some(2))]);
    assert_eq!(
        focused.state.events,
        [
            Clipboard(None),
            Primary(None),
            Clipboard(Some(0)),
            Clipboard(Some(1)),
            Clipboard(Some(2))
        ]
    );
    assert_eq!(focused.state.offers[2].mime_types, ["text/uri-list"]);

    let pipe = focused.receive(2, "text/uri-list");
    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(manager.source(own).asked, ["text/uri-list"]);
    manager.answer(own, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");
    settle_and_rest(&mut compositor);
}

/// Story 5: the client whose sources hold the clipboard and the primary selection leaves while
/// another client waits on a transfer from it. The client with the focus and the data-control
/// client are told both selections are empty, and the waiting pipe ends: Yuna kept no copy of it.
#[test]
fn the_selections_empty_when_their_client_leaves() {
    let mut compositor = manual_compositor();
    let mut leaving = SelectionClient::connect(&mut compositor);
    let mut focused = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut leaving, RED, boundary(start, 1));
    let serial = leaving.enter_serial();
    let clipboard = leaving.set_clipboard(&[TEXT], serial);
    leaving.set_primary(&[TEXT], serial);
    leaving.roundtrip(&mut compositor);

    open_with_focus(&mut compositor, &mut focused, BLUE, boundary(start, 2));
    manager.roundtrip(&mut compositor);
    assert_eq!(focused.state.events, [Clipboard(Some(0)), Primary(Some(1))]);
    assert_eq!(
        manager.state.events,
        [
            ControlClipboard(None),
            ControlPrimary(None),
            ControlClipboard(Some(0)),
            ControlPrimary(Some(1))
        ]
    );

    // A transfer starts: the leaving client holds the pipe and has not written yet.
    let pipe = focused.receive(0, TEXT);
    focused.roundtrip(&mut compositor);
    leaving.roundtrip(&mut compositor);
    assert_eq!(leaving.source(clipboard).asked, [TEXT]);
    drop(leaving);

    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    let mut told_focused = focused.state.events[2..].to_vec();
    told_focused.sort();
    assert_eq!(told_focused, [Clipboard(None), Primary(None)]);
    let mut told_manager = manager.state.events[4..].to_vec();
    told_manager.sort();
    assert_eq!(told_manager, [ControlClipboard(None), ControlPrimary(None)]);
    assert_eq!(pipe.read_all(), b"");
    settle_and_rest(&mut compositor);
}

/// Story 5, misbehaving requests: a source destroyed as soon as it is set, a receive from a
/// selection whose source is gone, a MIME type never offered, an offer destroyed while its
/// transfer runs, and a drag with no pointer to start it. Each pipe that cannot be served ends
/// at once; the drag is refused, never half-started; and another client keeps its frame
/// callbacks.
#[test]
fn misbehaving_selection_requests_leave_the_others_running() {
    let mut compositor = manual_compositor();
    let mut other = SelectionClient::connect(&mut compositor);
    let mut client = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut other, RED, boundary(start, 1));
    open_with_focus(&mut compositor, &mut client, BLUE, boundary(start, 2));
    let serial = client.enter_serial();
    assert_eq!(client.state.events, [Clipboard(None), Primary(None)]);

    // A source destroyed at once: the clipboard empties, and its offer serves nothing.
    let gone = client.set_clipboard(&[TEXT], serial);
    client.destroy_source(gone);
    client.roundtrip(&mut compositor);
    assert_eq!(
        client.state.events[2..],
        [Clipboard(Some(0)), Clipboard(None)]
    );
    let pipe = client.receive(0, TEXT);
    client.roundtrip(&mut compositor);
    assert_eq!(pipe.read_all(), b"");

    // A MIME type never offered: refused, and the source is not asked.
    let source = client.set_clipboard(&[TEXT], serial);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.events[4..], [Clipboard(Some(1))]);
    let pipe = client.receive(1, "image/png");
    client.roundtrip(&mut compositor);
    assert_eq!(pipe.read_all(), b"");
    assert!(client.source(source).asked.is_empty());

    // An offer destroyed while its transfer runs: the pipe still goes to the source.
    let pipe = client.receive(1, TEXT);
    client.destroy_offer(1);
    client.roundtrip(&mut compositor);
    assert_eq!(client.source(source).asked, [TEXT]);
    client.answer(source, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");

    // A drag with no pointer grab: refused, with no event to the device or the source.
    let surface = client.client.window(0).surface.clone();
    let dragged = client.start_drag(&[TEXT], &surface, serial);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.events.len(), 5);
    let dragged = client.source(dragged);
    assert_eq!(dragged.drag_events, 0);
    assert!(dragged.asked.is_empty() && !dragged.cancelled);

    // The other client keeps its frame callbacks.
    let window = 0;
    other.client.request_frame(window);
    other.client.commit(window);
    other.roundtrip(&mut compositor);
    let frames_before = other.client.window(window).frames.len();
    advance_to(&mut compositor, &mut other.client, boundary(start, 3));
    assert_eq!(
        other.client.window(window).frames[frames_before..],
        [millis(boundary(start, 3) - LEAD)]
    );
    settle_and_rest(&mut compositor);
}

/// A data-control client that sets the clipboard twice to one source breaks the protocol: it is
/// disconnected alone, its selection empties, and the client with the focus keeps running.
#[test]
fn a_data_control_client_that_breaks_the_protocol_leaves_alone() {
    let mut compositor = manual_compositor();
    let mut focused = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut focused, RED, boundary(start, 1));

    let source = manager.control_set_clipboard(&[TEXT]);
    manager.control_set_clipboard_source(source);
    // Its requests go out; it is not read again, for its connection ends in a protocol error.
    manager
        .client
        .connection()
        .flush()
        .expect("the requests go out");
    focused.roundtrip(&mut compositor);
    assert_eq!(
        focused.state.events,
        [
            Clipboard(None),
            Primary(None),
            Clipboard(Some(0)),
            Clipboard(None)
        ]
    );
    // The manager reads what Yuna sent last: `used_source` (1), on its device.
    if let Some(guard) = manager.client.connection().prepare_read() {
        assert!(guard.read().is_err(), "the manager's connection ends");
    }
    let error = manager
        .client
        .connection()
        .protocol_error()
        .expect("the manager got a protocol error");
    assert_eq!(
        (error.object_interface.as_str(), error.code),
        ("ext_data_control_device_v1", 1)
    );

    let window = 0;
    focused.client.request_frame(window);
    focused.client.commit(window);
    focused.roundtrip(&mut compositor);
    let frames_before = focused.client.window(window).frames.len();
    advance_to(&mut compositor, &mut focused.client, boundary(start, 2));
    assert_eq!(
        focused.client.window(window).frames[frames_before..],
        [millis(boundary(start, 2) - LEAD)]
    );
    settle_and_rest(&mut compositor);
}

/// When the last window closes, no client has the focus, so none may set the selections or is
/// offered them: the client whose window closed is told nothing of a new clipboard, and its own
/// request is ignored. Its next window takes the focus, and is offered the clipboard.
#[test]
fn a_client_whose_window_closed_is_offered_nothing() {
    let mut compositor = manual_compositor();
    let mut client = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut client, RED, boundary(start, 1));
    let serial = client.enter_serial();
    assert_eq!(client.state.events, [Clipboard(None), Primary(None)]);

    client.client.close(0);
    client.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut client.client, boundary(start, 2));
    assert!(
        compositor
            .layout()
            .arrange(OUTPUT)
            .expect("the output")
            .is_empty()
    );

    manager.control_set_clipboard(&[TEXT]);
    manager.roundtrip(&mut compositor);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.events, [Clipboard(None), Primary(None)]);
    assert!(client.state.offers.is_empty());

    client.set_clipboard(&["text/plain"], serial);
    client.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(
        manager.state.events,
        [
            ControlClipboard(None),
            ControlPrimary(None),
            ControlClipboard(Some(0))
        ]
    );

    open_with_focus(&mut compositor, &mut client, BLUE, boundary(start, 3));
    assert_eq!(client.state.enters.len(), 2);
    assert_eq!(
        client.state.events[2..],
        [Clipboard(Some(0)), Primary(None)]
    );
    assert_eq!(client.state.offers[0].mime_types, [TEXT]);
    settle_and_rest(&mut compositor);
}

/// The client with the focus, whose sources hold both selections, leaves. Its window closes, so
/// the focus goes to the other client's window at the next boundary: that client is told both
/// selections are empty, as is the data-control client, and Yuna rests.
#[test]
fn the_selections_empty_when_the_focused_client_leaves() {
    let mut compositor = manual_compositor();
    let mut other = SelectionClient::connect(&mut compositor);
    let mut focused = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut other, BLUE, boundary(start, 1));
    open_with_focus(&mut compositor, &mut focused, RED, boundary(start, 2));
    focused.set_clipboard(&[TEXT], focused.enter_serial());
    focused.set_primary(&[TEXT], focused.enter_serial());
    focused.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(
        manager.state.events,
        [
            ControlClipboard(None),
            ControlPrimary(None),
            ControlClipboard(Some(0)),
            ControlPrimary(Some(1))
        ]
    );

    drop(focused);
    other.roundtrip(&mut compositor);
    advance_to(&mut compositor, &mut other.client, boundary(start, 3));
    other.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(other.state.enters.len(), 2);
    // Told at its first focus, then again when the focus came back.
    assert_eq!(
        other.state.events,
        [
            Clipboard(None),
            Primary(None),
            Clipboard(None),
            Primary(None)
        ]
    );
    assert_eq!(
        manager.state.events[4..],
        [ControlClipboard(None), ControlPrimary(None)]
    );
    settle_and_rest(&mut compositor);
}

/// A device made once its client has the focus is offered the selections there now: a program
/// that makes its device late, a clipboard library loaded at the first paste, pastes at once.
#[test]
fn a_device_made_after_the_focus_is_offered_the_clipboard() {
    let mut compositor = manual_compositor();
    let mut client = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut client, RED, boundary(start, 1));
    client.set_clipboard(&[TEXT], client.enter_serial());
    client.roundtrip(&mut compositor);
    let before = client.state.events.len();
    client.add_data_devices(1);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.events[before..], [Clipboard(Some(1))]);
    assert_eq!(client.state.offers[1].mime_types, [TEXT]);
    settle_and_rest(&mut compositor);
}

/// The same source set again, and an empty clipboard emptied, change nothing: no client is told
/// anything, and the source is not cancelled.
#[test]
fn a_selection_that_does_not_change_is_not_told_again() {
    let mut compositor = manual_compositor();
    let mut client = SelectionClient::connect(&mut compositor);
    let mut manager = SelectionClient::connect_data_control(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut client, RED, boundary(start, 1));
    let serial = client.enter_serial();

    client.clear_clipboard(serial);
    client.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(client.state.events, [Clipboard(None), Primary(None)]);
    assert_eq!(
        manager.state.events,
        [ControlClipboard(None), ControlPrimary(None)]
    );

    let source = client.set_clipboard(&[TEXT], serial);
    client.set_clipboard_source(source, serial);
    client.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert!(!client.source(source).cancelled);
    assert_eq!(client.state.events[2..], [Clipboard(Some(0))]);
    assert_eq!(manager.state.events[2..], [ControlClipboard(Some(0))]);
    settle_and_rest(&mut compositor);
}

/// A source keeps 256 MIME types, and 16 KiB of their names, at most: the first ones, the rest
/// left out, so that one program's copy never fills another's buffer. Both programs go on.
#[test]
fn the_mime_types_of_a_source_are_bounded() {
    let mut compositor = manual_compositor();
    let mut client = SelectionClient::connect(&mut compositor);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut client, RED, boundary(start, 1));
    let serial = client.enter_serial();

    let names: Vec<String> = (0..1000).map(|n| format!("a/{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    client.set_clipboard(&names, serial);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.offers[0].mime_types, names[..256]);

    // 3,000 bytes each: 5 hold in 16 KiB.
    let long: Vec<String> = (0..30).map(|n| format!("{n:03000}")).collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    client.set_clipboard(&long, serial);
    client.roundtrip(&mut compositor);
    assert_eq!(client.state.offers[1].mime_types, long[..5]);
    settle_and_rest(&mut compositor);
}

/// A client's devices past 8 on a seat are inert: a copy tells 8 of them, however many it
/// makes, and the client goes on.
#[test]
fn a_clients_devices_are_bounded() {
    let mut compositor = manual_compositor();
    let mut client = SelectionClient::connect(&mut compositor);
    client.add_data_devices(100);
    let start = compositor.now();
    open_with_focus(&mut compositor, &mut client, RED, boundary(start, 1));
    let before = client.state.events.len();
    client.set_clipboard(&[TEXT], client.enter_serial());
    client.roundtrip(&mut compositor);
    // One of the 8 is its primary selection's.
    assert_eq!(client.state.events.len() - before, 7);
    settle_and_rest(&mut compositor);
}

/// Two clients of an agent's seat, each with a window and the seat's pointer, the second's with
/// the keyboard.
struct TwoWindows {
    compositor: Compositor,
    seat: SeatId,
    /// The windows of [`TwoWindows::clients`], in order.
    windows: Vec<WindowId>,
    clients: [SelectionClient; 2],
}

/// The client whose window has no keyboard at first, and the one whose has it.
const BEHIND: usize = 0;
const FRONT: usize = 1;

impl TwoWindows {
    fn open() -> TwoWindows {
        let (mut compositor, seat, _) = two_seats();
        let clients = [(); 2].map(|()| {
            let mut client = SelectionClient::connect_to(&mut compositor, seat);
            client.take_pointer(&mut compositor);
            open(&mut compositor, &mut client.client);
            client
        });
        let windows = windows_of(&compositor, seat);
        assert_eq!(compositor.keyboard_window(seat), Some(windows[FRONT]));
        TwoWindows {
            compositor,
            seat,
            windows,
            clients,
        }
    }

    /// Clicks the window of client `at`, which takes the keyboard and reads the click: its
    /// press's serial.
    fn click(&mut self, at: usize) -> u32 {
        let (output, x, y) = inside(&self.compositor, self.windows[at]);
        self.compositor
            .pointer_move(self.seat, Some(output), x, y)
            .expect("a move");
        for pressed in [true, false] {
            self.compositor
                .pointer_button(self.seat, BUTTON_LEFT, pressed)
                .expect("a button");
        }
        self.roundtrip();
        self.clients[at].press_serial()
    }

    fn roundtrip(&mut self) {
        for client in &mut self.clients {
            client.roundtrip(&mut self.compositor);
        }
    }

    /// Client `at` copies in answer to `serial`: whether it was refused.
    fn copy(&mut self, at: usize, serial: u32) -> bool {
        let source = self.clients[at].set_clipboard(&[TEXT], serial);
        self.clients[at].roundtrip(&mut self.compositor);
        self.roundtrip();
        self.clients[at].source(source).cancelled
    }

    /// How many times client `at` was told a new clipboard.
    fn told(&self, at: usize) -> usize {
        let events = &self.clients[at].state.events;
        events
            .iter()
            .filter(|e| matches!(e, Clipboard(Some(_))))
            .count()
    }
}

/// A client copies late, once the keyboard left it for another window: it names the click it
/// answers, and the client with the keyboard is offered the copy. A menu that never takes the
/// keyboard copies so too. It may copy again for the same click.
#[test]
fn a_client_without_the_focus_copies_in_answer_to_a_click() {
    let mut two = TwoWindows::open();
    let click = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    assert_eq!(
        two.compositor.keyboard_window(two.seat),
        Some(two.windows[FRONT])
    );
    assert!(!two.copy(BEHIND, click));
    assert_eq!(two.told(FRONT), 1);
    assert!(!two.copy(BEHIND, click));
    assert_eq!(two.told(FRONT), 2);
}

/// A client left behind cannot undo a newer copy: its own click came before the click the last
/// copy answered, and the other's click was never sent to it. Its source set again, still the
/// clipboard, is not cancelled.
#[test]
fn a_copy_older_than_the_last_is_refused() {
    let mut two = TwoWindows::open();
    let old = two.click(BEHIND);
    let held = two.clients[BEHIND].set_clipboard(&[TEXT], old);
    let newer = two.click(FRONT);
    settle(&mut two.compositor);
    assert_eq!(
        two.compositor.keyboard_window(two.seat),
        Some(two.windows[FRONT])
    );
    two.clients[BEHIND].set_clipboard_source(held, NEVER_SENT);
    two.roundtrip();
    assert!(!two.clients[BEHIND].source(held).cancelled);

    assert!(!two.copy(FRONT, newer));
    assert!(two.clients[BEHIND].source(held).cancelled, "replaced");
    let told = two.told(FRONT);
    for serial in [old, newer, NEVER_SENT] {
        assert!(two.copy(BEHIND, serial), "serial {serial} is refused");
    }
    assert_eq!(two.told(FRONT), told);
}

/// Yuna remembers a seat's last 128 actions: a client that names an older one is refused, as if
/// it had never been sent it.
#[test]
fn a_seat_remembers_its_last_actions_alone() {
    let mut two = TwoWindows::open();
    let click = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    // The click's press is followed by its release, the other click's two, then 62 taps: 128
    // actions, the press the first of them.
    let tap = |two: &mut TwoWindows, count: usize| {
        for _ in 0..count {
            two.compositor.tap_keys(two.seat, "a").expect("a tap");
        }
        two.roundtrip();
    };
    tap(&mut two, 62);
    assert!(!two.copy(BEHIND, click));
    tap(&mut two, 1);
    assert!(two.copy(BEHIND, click));
}

/// Data control and virtual input together on an agent's seat, as a program's own test drives it:
/// a virtual pointer clicks the window, whose client copies in answer; the data-control client
/// reads that copy, and its own is offered to the client. The data-control client of another seat
/// is told nothing of it.
#[test]
fn data_control_serves_its_own_seat_beside_virtual_input() {
    let (mut compositor, seat, other_seat) = two_seats();
    let mut client = SelectionClient::connect_to(&mut compositor, seat);
    client.take_pointer(&mut compositor);
    open(&mut compositor, &mut client.client);
    let mut manager = SelectionClient::connect_data_control_to(&mut compositor, seat);
    let mut elsewhere = SelectionClient::connect_data_control_to(&mut compositor, other_seat);
    let mut driver = VirtualDriver::connect(&mut compositor, seat);
    let pointer = driver.add_pointer(None);
    driver.move_to(pointer, (100, 100), (1920, 1080));
    driver.button(pointer, BUTTON_LEFT, true);
    driver.button(pointer, BUTTON_LEFT, false);
    driver.roundtrip(&mut compositor);
    client.roundtrip(&mut compositor);

    let copied = client.set_clipboard(&[TEXT], client.press_serial());
    client.roundtrip(&mut compositor);
    manager.roundtrip(&mut compositor);
    assert_eq!(
        manager.state.events,
        [
            ControlClipboard(None),
            ControlPrimary(None),
            ControlClipboard(Some(0))
        ]
    );
    let pipe = manager.receive(0, TEXT);
    manager.roundtrip(&mut compositor);
    client.roundtrip(&mut compositor);
    client.answer(copied, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");

    manager.control_set_clipboard(&["text/uri-list"]);
    manager.roundtrip(&mut compositor);
    client.roundtrip(&mut compositor);
    assert!(client.source(copied).cancelled);
    let offer = client.state.offers.last().expect("an offer");
    assert_eq!(offer.mime_types, ["text/uri-list"]);

    elsewhere.roundtrip(&mut compositor);
    assert_eq!(
        elsewhere.state.events,
        [ControlClipboard(None), ControlPrimary(None)]
    );
}

/// A copy through data control, which names no action, counts as an answer to the seat's last: a
/// client left behind does not undo it with an older click.
#[test]
fn a_data_control_copy_is_not_undone_by_an_older_click() {
    let mut two = TwoWindows::open();
    let click = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    let mut manager = SelectionClient::connect_data_control_to(&mut two.compositor, two.seat);
    let own = manager.control_set_clipboard(&[TEXT]);
    manager.roundtrip(&mut two.compositor);
    assert!(two.copy(BEHIND, click));
    manager.roundtrip(&mut two.compositor);
    assert!(!manager.source(own).cancelled);
}

/// A source another replaced is not the clipboard again: its client was told so. Were it let, a
/// request of a few bytes would have Yuna send all its types to the others, each time.
#[test]
fn a_source_replaced_is_not_set_again() {
    let mut two = TwoWindows::open();
    let click = two.click(FRONT);
    let replaced = two.clients[FRONT].set_clipboard(&[TEXT], click);
    assert!(!two.copy(FRONT, click));
    two.roundtrip();
    assert!(two.clients[FRONT].source(replaced).cancelled);
    let told = two.told(FRONT);
    two.clients[FRONT].set_clipboard_source(replaced, click);
    two.roundtrip();
    assert_eq!(two.told(FRONT), told);
}

/// A client that copies many times at once, as many types as it may, ends neither the client with
/// the keyboard, which has as many devices as it may, nor a clipboard manager: each is told the
/// first copy and the last.
#[test]
fn copies_made_at_once_end_no_other_client() {
    const COPIES: usize = 9;
    let types: Vec<String> = (0..64).map(|n| format!("{n:0255}")).collect();
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    let mut two = TwoWindows::open();
    let click = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    two.clients[FRONT].add_data_devices(6);
    let mut manager = SelectionClient::connect_data_control_to(&mut two.compositor, two.seat);
    two.roundtrip();
    let (told, managed) = (two.told(FRONT), manager.state.events.len());
    for _ in 0..COPIES {
        two.clients[BEHIND].set_clipboard(&types, click);
    }
    two.roundtrip();
    manager.roundtrip(&mut two.compositor);
    assert_eq!(two.told(FRONT) - told, 2 * 7, "by each of its 7 devices");
    assert_eq!(manager.state.events.len() - managed, 2);
    let sources = &two.clients[BEHIND].state.sources;
    assert_eq!(sources.iter().filter(|s| s.cancelled).count(), COPIES - 1);
}

/// The client with the keyboard copies without naming an action: its copy counts as answering the
/// seat's last, and one left behind does not undo it in answer to its older click.
#[test]
fn a_copy_that_names_no_action_answers_the_seats_last() {
    let mut two = TwoWindows::open();
    let behind = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    assert!(
        !two.copy(FRONT, 0),
        "the client with the keyboard always may"
    );
    assert!(two.copy(BEHIND, behind), "an older click undoes nothing");
}

/// The client with the keyboard copies again, naming an older click than the one the clipboard was
/// last set for: it may, and no client left behind undoes it for a click between the two.
#[test]
fn an_older_answer_does_not_lower_what_the_next_must_answer() {
    let mut two = TwoWindows::open();
    let front = two.click(FRONT);
    let behind = two.click(BEHIND);
    two.click(FRONT);
    settle(&mut two.compositor);
    let mut manager = SelectionClient::connect_data_control_to(&mut two.compositor, two.seat);
    manager.control_set_clipboard(&[TEXT]);
    manager.roundtrip(&mut two.compositor);
    assert!(
        !two.copy(FRONT, front),
        "the client with the keyboard always may"
    );
    assert!(
        two.copy(BEHIND, behind),
        "a click before the last copy undoes nothing"
    );
}

/// A client is told the clipboard before its keyboard enters, as `wl_data_device` asks: a program
/// that pastes on the `enter` finds what was copied elsewhere.
#[test]
fn the_clipboard_is_told_before_the_keyboard_enters() {
    let mut two = TwoWindows::open();
    let front = two.click(FRONT);
    settle(&mut two.compositor);
    assert!(!two.copy(FRONT, front));
    let told = two.told(BEHIND);
    let enters = two.clients[BEHIND].state.enters.len();
    two.click(BEHIND);
    settle(&mut two.compositor);
    two.roundtrip();
    assert_eq!(two.told(BEHIND), told + 1);
    let state = &two.clients[BEHIND].state;
    assert_eq!(state.enters.len(), enters + 1);
    let had = state.events_at_enters[enters];
    let before = state.events[..had]
        .iter()
        .filter(|e| matches!(e, Clipboard(Some(_))))
        .count();
    assert_eq!(before, told + 1, "the offer came after the enter");
}
