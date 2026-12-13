//! Minimising an X11 window
//! ([ADR-0168](../../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)):
//! its client asks with `WM_CHANGE_STATE` and `IconicState` (ICCCM 4.1.4), or by adding
//! `_NET_WM_STATE_HIDDEN` (EWMH), or the command `Minimise` names it; Yuna takes it out of the
//! layout and sets its `WM_STATE` to `IconicState` and its `_NET_WM_STATE` to hold
//! `_NET_WM_STATE_HIDDEN`. `_NET_ACTIVE_WINDOW` or `FocusWindow` brings it back to its place, its
//! `WM_STATE` `NormalState` again and `_NET_WM_STATE_HIDDEN` gone.

use std::time::{Duration, Instant};

use x11rb::protocol::xproto::Window;
use yuna::{ClockMode, Compositor, WindowDescription};
use yuna_ipc::{Caller, Command};
use yuna_types::WindowId;

use crate::x11_client::{PATIENCE, WindowSpec, X11Client, step};
use crate::x11_windows::{X11Seat, at_1_5, off, open_drawn, wait};

/// ICCCM's `WM_STATE` values (4.1.3.1).
const NORMAL_STATE: u32 = 1;
const ICONIC_STATE: u32 = 3;

/// How `window` is described, once `wanted` holds of it.
fn described_once(
    compositor: &mut Compositor,
    window: WindowId,
    what: &str,
    wanted: impl Fn(&WindowDescription) -> bool,
) -> WindowDescription {
    wait(compositor, what, |compositor| {
        compositor
            .windows()
            .into_iter()
            .find(|description| description.id == window && wanted(description))
    })
}

/// Waits until `window`'s `WM_STATE` is `state` and its `_NET_WM_STATE` holds
/// `_NET_WM_STATE_HIDDEN` exactly when `hidden`.
fn told_x11(
    compositor: &mut Compositor,
    client: X11Client,
    window: Window,
    state: u32,
    hidden: bool,
) -> X11Client {
    step(compositor, client, move |client| {
        let hidden_atom = client.atoms._NET_WM_STATE_HIDDEN;
        let deadline = Instant::now() + PATIENCE;
        loop {
            let wm_state = client.wm_state(window)?;
            let net_wm_state = client.net_wm_state(window)?;
            if wm_state == Some(state) && net_wm_state.contains(&hidden_atom) == hidden {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "its WM_STATE stays {wm_state:?} and its _NET_WM_STATE {net_wm_state:?}"
                ));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    })
    .0
}

/// An X11 program with two windows iconifies the second, which is focused: Yuna minimises it,
/// the focus goes to the first, and X11 is told it is iconic and hidden. The program then asks
/// to activate it, as its own window has the focus: it comes back in its place, focused, normal
/// again.
#[test]
fn an_x11_window_iconified_is_minimised_and_comes_back_when_its_program_activates_it() {
    let mut seat = X11Seat::new("iconified", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (client, _, first, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named("first"));
    let (client, window, second, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named("second"));
    let place = described_once(
        &mut seat.compositor,
        second.id,
        "the second is placed",
        |d| d.focused && d.place.is_some(),
    )
    .place;
    let client = told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);

    let (client, ()) = step(&mut seat.compositor, client, move |client| {
        client.iconify(window)
    });
    let minimised = described_once(&mut seat.compositor, second.id, "it is minimised", |d| {
        d.minimised
    });
    assert_eq!((minimised.output, minimised.place), (None, None));
    assert_eq!(seat.compositor.layout().focused(seat.seat), Some(first.id));
    let client = told_x11(&mut seat.compositor, client, window, ICONIC_STATE, true);

    let (client, ()) = step(&mut seat.compositor, client, move |client| {
        client.ask_active(window)
    });
    let back = described_once(&mut seat.compositor, second.id, "it comes back", |d| {
        !d.minimised && d.focused && d.place.is_some()
    });
    assert_eq!(back.place, place, "in its place");
    told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);
}

/// An X11 window that adds `_NET_WM_STATE_HIDDEN` to its states is minimised, told iconic; the
/// command `FocusWindow` brings it back, told normal.
#[test]
fn an_x11_window_asking_to_be_hidden_is_minimised_and_focus_window_brings_it_back() {
    let mut seat = X11Seat::new("asks-hidden", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (client, window, described, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named("hidden"));
    let client = told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);

    let (client, ()) = step(&mut seat.compositor, client, move |client| {
        client.ask_hidden(window)
    });
    described_once(&mut seat.compositor, described.id, "it is minimised", |d| {
        d.minimised
    });
    let client = told_x11(&mut seat.compositor, client, window, ICONIC_STATE, true);

    let id = seat.seat;
    seat.compositor
        .command(Caller::on_seat(id), Command::FocusWindow(described.id))
        .expect("the window comes back");
    described_once(&mut seat.compositor, described.id, "it comes back", |d| {
        !d.minimised && d.focused
    });
    told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);
}

/// Removing or toggling `_NET_WM_STATE_HIDDEN` minimises nothing, as EWMH advises a manager: a
/// window hidden by its workspace holds that state already, and its client's toggle must not
/// minimise it. The same client then adds it to a second window: once that one is minimised,
/// Yuna has read the first window's messages, which X11 and the manager keep in order.
#[test]
fn an_x11_window_removing_or_toggling_hidden_is_not_minimised() {
    let mut seat = X11Seat::new("toggles-hidden", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (client, toggled, first, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named("toggles"));
    let (client, marker, second, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named("marker"));
    // The client is kept to the end: dropped, it closes its connection, which destroys both
    // windows, and the marker could close before it is seen minimised.
    let (_client, ()) = step(&mut seat.compositor, client, move |client| {
        const REMOVE: u32 = 0;
        const TOGGLE: u32 = 2;
        client.change_hidden(toggled, TOGGLE)?;
        client.change_hidden(toggled, REMOVE)?;
        client.ask_hidden(marker)
    });
    described_once(
        &mut seat.compositor,
        second.id,
        "the marker is minimised",
        |d| d.minimised,
    );
    let after = described_once(
        &mut seat.compositor,
        first.id,
        "the first is listed",
        |_| true,
    );
    assert!(!after.minimised);
}

/// An X11 window the command `Minimise` names is minimised as one whose client asked: told
/// iconic and hidden; `FocusWindow` brings it back, told normal
/// ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
#[test]
fn an_x11_window_minimised_by_the_command_is_told_iconic_and_focus_window_brings_it_back() {
    let mut seat = X11Seat::new("command-minimised", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (client, window, described, _) = open_drawn(
        &mut seat.compositor,
        client,
        &WindowSpec::named("minimised"),
    );
    let client = told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);

    let caller = Caller::on_seat(seat.seat);
    seat.compositor
        .command(caller, Command::Minimise(Some(described.id)))
        .expect("the window is minimised");
    let minimised = described_once(&mut seat.compositor, described.id, "it is minimised", |d| {
        d.minimised
    });
    assert_eq!((minimised.output, minimised.place), (None, None));
    let client = told_x11(&mut seat.compositor, client, window, ICONIC_STATE, true);

    seat.compositor
        .command(caller, Command::FocusWindow(described.id))
        .expect("the window comes back");
    described_once(&mut seat.compositor, described.id, "it comes back", |d| {
        !d.minimised && d.focused
    });
    told_x11(&mut seat.compositor, client, window, NORMAL_STATE, false);
}
