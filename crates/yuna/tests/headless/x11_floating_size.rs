//! A floating X11 window given a size by the command `SetFloatingSize`
//! ([ADR-0183](../../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)):
//! X11 configures it to that size from its corner, its next commit answers, and the layout places
//! it at what it committed; it then follows the sizes it chooses, as a floating window that
//! chooses its own. Given the size it has, it is told it all the same, so that its next commit
//! ends the ask. The seat's output is 2880 × 1620 at 1.5, XWayland's scale S: an X11 window is
//! its logical size × 1.5 in X11 pixels.

use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _, Window};
use yuna::{ClockMode, Compositor, WindowDescription};
use yuna_ipc::{Caller, Command};
use yuna_types::{Rect, WindowId};

use crate::x11_client::{Geometry, Image, WindowSpec, X11Client, step};
use crate::x11_windows::{X11Seat, at_1_5, geometry_becomes, off, open_drawn, rest, wait};

/// How `window` is described once `wanted` holds of it and of the layout, no arrangement
/// pending: what the description says is then what the last arrangement told the window.
fn settled(
    compositor: &mut Compositor,
    window: WindowId,
    what: &str,
    wanted: impl Fn(&Compositor, &WindowDescription) -> bool,
) -> WindowDescription {
    wait(compositor, what, |compositor| {
        if compositor.arrangement_pending() {
            return None;
        }
        compositor
            .windows()
            .into_iter()
            .find(|description| description.id == window && wanted(compositor, description))
    })
}

/// Opens an X11 window titled `title` and makes it float, at its tiled size; returns it, its id
/// and its place once floating.
fn open_floating(seat: &mut X11Seat, title: &str) -> (X11Client, Window, WindowId, Rect) {
    let client = seat.client();
    let (client, window, described, _) =
        open_drawn(&mut seat.compositor, client, &WindowSpec::named(title));
    let id = described.id;
    seat.compositor
        .command(
            Caller::on_seat(seat.seat),
            Command::SetFloating {
                window: Some(id),
                on: true,
            },
        )
        .expect("the window floats");
    let floating = settled(&mut seat.compositor, id, "it floats", |_, d| {
        d.floating && d.place.is_some()
    });
    (client, window, id, floating.place.expect("its place"))
}

/// Draws [`Image::sharp`] into `window` at `width` × `height` X11 pixels: what Xwayland then
/// commits is the window's answer.
fn draw(
    compositor: &mut Compositor,
    client: X11Client,
    window: Window,
    width: u32,
    height: u32,
) -> X11Client {
    step(compositor, client, move |client| {
        client.draw(window, &Image::sharp(width, height))
    })
    .0
}

/// A floating X11 window given 400 × 300 is configured to 600 × 450 X11 pixels from its corner;
/// once it draws at that size, its commit ends the ask and it is placed at 400 × 300 from the
/// same corner. Then it asks 360 × 240 pixels itself: granted, since it chooses its own size
/// again, and the window follows, 240 × 160 from its corner.
#[test]
fn a_floating_x11_window_given_a_size_is_configured_to_it_and_placed_at_what_it_commits() {
    let mut seat = X11Seat::new("floating-size", &[at_1_5()], ClockMode::Real, off());
    let (client, window, id, corner) = open_floating(&mut seat, "sized");
    let caller = Caller::on_seat(seat.seat);
    let x11_corner = (
        (corner.x * 1.5).round() as i32,
        (corner.y * 1.5).round() as i32,
    );

    seat.compositor
        .command(
            caller,
            Command::SetFloatingSize {
                window: Some(id),
                width: 400,
                height: 300,
            },
        )
        .expect("the window is given a size");
    let told = Geometry {
        x: x11_corner.0,
        y: x11_corner.1,
        width: 600,
        height: 450,
    };
    let client = geometry_becomes(&mut seat.compositor, client, window, told);
    let client = draw(&mut seat.compositor, client, window, 600, 450);
    // X11 acknowledges no configure: a commit Xwayland sent at the floating window's old size,
    // still on its way when the command came, can end the ask. The window then follows its next
    // commit, at the size X11 was configured to, so what the story waits for is that outcome.
    let sized = Rect::new(corner.x, corner.y, 400.0, 300.0);
    let answered = settled(
        &mut seat.compositor,
        id,
        "its answer ends the ask, and it is placed at what it committed",
        |c, d| !c.layout().awaits_commit(id) && d.place == Some(sized),
    );
    assert!(answered.floating);

    // Its own size, asked by its client, is granted and followed.
    let client = step(&mut seat.compositor, client, move |client| {
        client
            .connection
            .configure_window(window, &ConfigureWindowAux::new().width(360).height(240))
            .map_err(|e| e.to_string())?;
        client.sync()
    })
    .0;
    let chosen = Geometry {
        width: 360,
        height: 240,
        ..told
    };
    let client = geometry_becomes(&mut seat.compositor, client, window, chosen);
    let _client = draw(&mut seat.compositor, client, window, 360, 240);
    let followed = Rect::new(corner.x, corner.y, 240.0, 160.0);
    settled(
        &mut seat.compositor,
        id,
        "it follows its own size",
        |_, d| d.place == Some(followed),
    );
    seat.compositor
        .check_windows()
        .expect("the layout and the shells agree");
}

/// A floating X11 window given the size it has is told it all the same, a `ConfigureNotify` of
/// that size, though nothing changes in X11: X11 acknowledges no configure, so its next commit,
/// of the same size, answers, and ends the ask. Told nothing, it would await a commit until it
/// happened to draw again.
#[test]
fn a_floating_x11_window_given_the_size_it_has_is_told_it_and_its_next_commit_ends_the_ask() {
    let mut seat = X11Seat::new("floating-same-size", &[at_1_5()], ClockMode::Real, off());
    let (client, window, id, place) = open_floating(&mut seat, "same-size");
    assert_eq!((place.w.fract(), place.h.fract()), (0.0, 0.0), "{place:?}");
    let pixels = |logical: f64| (logical * 1.5).round() as u16;
    let (width, height) = (pixels(place.w), pixels(place.h));
    // Every event of its opening and its floating read and set aside.
    rest(&mut seat);
    let (client, _) = step(&mut seat.compositor, client, X11Client::take_events);

    seat.compositor
        .command(
            Caller::on_seat(seat.seat),
            Command::SetFloatingSize {
                window: Some(id),
                width: place.w as u32,
                height: place.h as u32,
            },
        )
        .expect("the window is given the size it has");
    let (client, _) = step(&mut seat.compositor, client, move |client| {
        client.wait_for("told its size again", |event| {
            matches!(event, Event::ConfigureNotify(notify)
                if notify.window == window && (notify.width, notify.height) == (width, height))
        })
    });
    let _client = draw(
        &mut seat.compositor,
        client,
        window,
        u32::from(width),
        u32::from(height),
    );
    let answered = settled(
        &mut seat.compositor,
        id,
        "its commit ends the ask",
        |c, _| !c.layout().awaits_commit(id),
    );
    assert_eq!(answered.place, Some(place), "placed at what it committed");
    seat.compositor
        .check_windows()
        .expect("the layout and the shells agree");
}
