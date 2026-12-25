//! What crosses between X11's selections and Wayland's beyond the bytes (`x11_selections.rs`):
//! text in the encoding X11's `STRING` names, Latin-1; the atoms Yuna has Xwayland make for
//! Wayland's MIME types, bounded; and a selection cleared on Wayland's side, which its X11 owner
//! loses.

use std::io::Write;
use std::thread;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, PropMode, Window};
use x11rb::wrapper::ConnectionExt as _;
use yuna::{ClockMode, MAX_X11_MIME_ATOMS};

use crate::selection_client::SelectionClient;
use crate::x11_client::{X11Client, step_pumping};
use crate::x11_selections::{
    Pasted, TEXT, WaylandPaste, atoms_of, clipboard, focus, last_offer, next_request, notify,
    open_wayland_window, open_x11_window, owner_becomes, paste, take_selection,
};
use crate::x11_windows::{X11Seat, at_1_5, off, pump, wait};

const PLAIN: &str = "text/plain";

/// The X11 window `window` pastes the clipboard as `target`, while the Wayland client's source
/// `source` writes `data` into each pipe it is sent.
fn x11_pastes_as(
    seat: &mut X11Seat,
    wl: &mut SelectionClient,
    client: X11Client,
    window: Window,
    target: Atom,
    source: usize,
    data: &[u8],
) -> (X11Client, Pasted) {
    let mut writers = Vec::new();
    let pasted = step_pumping(
        &mut seat.compositor,
        client,
        |compositor| {
            pump(compositor);
            wl.read_events();
            for pipe in wl.take_sent(source) {
                let data = data.to_vec();
                writers.push(thread::spawn(move || {
                    // A reader that gave up closes its end, and the write fails.
                    let _ = std::fs::File::from(pipe).write_all(&data);
                }));
            }
        },
        move |client| {
            let selection = atoms_of(client).CLIPBOARD;
            paste(client, window, selection, target)
        },
    );
    for writer in writers {
        writer.join().expect("the source's writer ends");
    }
    pasted
}

/// An X11 program that asks for `STRING` alone is given Latin-1, as ICCCM defines it: a short
/// text whole, and one past X11's maximum request through INCR, its characters cut anywhere by
/// the pieces; a character Latin-1 lacks becomes `?`.
#[test]
fn a_wayland_copy_is_pasted_as_string_in_latin1() {
    let mut seat = X11Seat::new("text-wl-string", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (mut client, window) = open_x11_window(&mut seat, client, "paster");
    let x11_id = seat
        .compositor
        .keyboard_window(seat.seat)
        .expect("the X11 window");
    let mut wl = SelectionClient::connect_to(&mut seat.compositor, seat.seat);
    open_wayland_window(&mut seat, &mut wl);
    let source = wl.set_clipboard(&[TEXT], wl.enter_serial());
    wl.roundtrip(&mut seat.compositor);
    focus(&mut seat, x11_id);

    // An odd number of bytes a line, so that every piece cuts its characters elsewhere.
    let lines = 60_000;
    let long = ("déjà vu, ".repeat(lines), b"d\xE9j\xE0 vu, ".repeat(lines));
    for (text, latin1) in [
        (
            "déjà vu, 10 €, ユナ".to_owned(),
            b"d\xE9j\xE0 vu, 10 ?, ??".to_vec(),
        ),
        long,
    ] {
        let string = AtomEnum::STRING.into();
        let (back, pasted) = x11_pastes_as(
            &mut seat,
            &mut wl,
            client,
            window,
            string,
            source,
            text.as_bytes(),
        );
        client = back;
        let (type_, pasted) = pasted.expect("the paste is answered");
        assert_eq!(type_, string);
        assert_eq!(pasted.len(), latin1.len());
        assert!(pasted == latin1, "Latin-1, whole and in order");
    }
}

/// An X11 program copies text it offers as `targets`, each with the type and the bytes of its
/// answer; the Wayland client with the keyboard pastes it as `text/plain`. Returns what it read,
/// and the target the program was asked for.
fn wayland_pastes_plain(
    story: &str,
    targets: impl Fn(&X11Client) -> Vec<(Atom, Atom, Vec<u8>)> + Send + 'static,
) -> (Vec<u8>, Atom) {
    let mut seat = X11Seat::new(story, &[at_1_5()], ClockMode::Real, off());
    let mut wl = SelectionClient::connect_to(&mut seat.compositor, seat.seat);
    open_wayland_window(&mut seat, &mut wl);
    let client = seat.client();
    let mut pasted = WaylandPaste::default();
    let (_client, asked) = step_pumping(
        &mut seat.compositor,
        client,
        |compositor| {
            pump(compositor);
            pasted.advance(&mut wl, PLAIN, clipboard);
        },
        move |client| {
            let atoms = atoms_of(client);
            let targets = targets(client);
            let owner = take_selection(client, atoms.CLIPBOARD)?;
            loop {
                let request = next_request(client, owner)?;
                let (to, property) = (request.requestor, request.property);
                if request.target == atoms.TARGETS {
                    let list: Vec<Atom> = targets.iter().map(|&(target, _, _)| target).collect();
                    client
                        .connection
                        .change_property32(PropMode::REPLACE, to, property, AtomEnum::ATOM, &list)
                        .map_err(|error| error.to_string())?;
                    notify(client, &request, property)?;
                    continue;
                }
                let (target, type_, data) = targets
                    .iter()
                    .find(|&&(target, _, _)| target == request.target)
                    .ok_or("a target it never offered")?;
                client
                    .connection
                    .change_property8(PropMode::REPLACE, to, property, *type_, data)
                    .map_err(|error| error.to_string())?;
                notify(client, &request, property)?;
                return Ok(*target);
            }
        },
    );
    wait(
        &mut seat.compositor,
        "the Wayland paste ends",
        |compositor| {
            pump(compositor);
            pasted.advance(&mut wl, PLAIN, clipboard);
            pasted.ended.map(|_| ())
        },
    );
    (pasted.data, asked)
}

/// An old X11 program's text, `STRING` alone, reaches Wayland's `text/plain` in UTF-8.
#[test]
fn an_x11_programs_string_reaches_wayland_in_utf8() {
    let string = Atom::from(AtomEnum::STRING);
    let (pasted, asked) = wayland_pastes_plain("text-x11-string", move |_| {
        vec![(string, string, b"d\xE9j\xE0 vu".to_vec())]
    });
    assert_eq!(asked, string);
    assert_eq!(String::from_utf8(pasted).expect("UTF-8"), "déjà vu");
}

/// An X11 program that offers `STRING` and `UTF8_STRING`: Wayland's `text/plain` comes from the
/// second, which has every character.
#[test]
fn plain_text_is_read_from_an_x11_programs_utf8_when_it_has_it() {
    let text = "10 €, ユナ";
    let (pasted, asked) = wayland_pastes_plain("text-x11-utf8", move |client| {
        let (string, utf8) = (AtomEnum::STRING.into(), atoms_of(client).UTF8_STRING);
        vec![
            (string, string, b"10 ?, ??".to_vec()),
            (utf8, utf8, text.as_bytes().to_vec()),
        ]
    });
    assert_ne!(asked, Atom::from(AtomEnum::STRING));
    assert_eq!(String::from_utf8(pasted).expect("UTF-8"), text);
}

/// The atoms of `client`'s clipboard owner's `TARGETS`, asked onto `window`.
fn targets(client: &mut X11Client, window: Window) -> Result<Vec<Atom>, String> {
    let atoms = atoms_of(client);
    let (_, list) = paste(client, window, atoms.CLIPBOARD, atoms.TARGETS)?.ok_or("refused")?;
    Ok(list
        .as_chunks()
        .0
        .iter()
        .map(|&atom| u32::from_ne_bytes(atom))
        .collect())
}

/// Whether X11 has an atom of `name`.
fn has_atom(client: &X11Client, name: &str) -> Result<bool, String> {
    let reply = client
        .connection
        .intern_atom(true, name.as_bytes())
        .map_err(|error| error.to_string())?
        .reply()
        .map_err(|error| error.to_string())?;
    Ok(reply.atom != x11rb::NONE)
}

/// A Wayland program copies ever new MIME types, 64 a copy: Xwayland, which never frees an atom,
/// is asked to make [`MAX_X11_MIME_ATOMS`] at most. Past them, a new type is not offered to X11,
/// while text, and a type X11 knows already, still are.
#[test]
fn ever_new_mime_types_make_a_bounded_number_of_atoms() {
    const A_COPY: usize = 64;
    let mut seat = X11Seat::new("text-mime-atoms", &[at_1_5()], ClockMode::Real, off());
    let client = seat.client();
    let (mut client, window) = open_x11_window(&mut seat, client, "paster");
    let x11_id = seat
        .compositor
        .keyboard_window(seat.seat)
        .expect("the X11 window");
    let mut wl = SelectionClient::connect_to(&mut seat.compositor, seat.seat);
    open_wayland_window(&mut seat, &mut wl);
    let copies = MAX_X11_MIME_ATOMS / A_COPY;
    for copy in 0..copies {
        let types: Vec<String> = (0..A_COPY)
            .map(|n| format!("application/x-new-{copy}-{n}"))
            .collect();
        let types: Vec<&str> = types.iter().map(String::as_str).collect();
        wl.set_clipboard(&types, wl.enter_serial());
        wl.roundtrip(&mut seat.compositor);
        // Each copy reaches X11: the manager takes the latest alone.
        let last = types[A_COPY - 1].to_owned();
        let (back, ()) = step_pumping(&mut seat.compositor, client, pump, move |client| {
            while !has_atom(client, &last)? {
                thread::yield_now();
            }
            Ok(())
        });
        client = back;
    }

    wl.set_clipboard(
        &["application/x-one-too-many", "application/x-new-0-0", TEXT],
        wl.enter_serial(),
    );
    wl.roundtrip(&mut seat.compositor);
    focus(&mut seat, x11_id);
    let (_client, ()) = step_pumping(&mut seat.compositor, client, pump, move |client| {
        let utf8_string = atoms_of(client).UTF8_STRING;
        // The copy before this one, whose types end with no text, may answer first.
        let offered = loop {
            let offered = targets(client, window)?;
            if offered.contains(&utf8_string) {
                break offered;
            }
            thread::yield_now();
        };
        if has_atom(client, "application/x-one-too-many")? {
            return Err("an atom past the bound is made".to_owned());
        }
        let known = client
            .connection
            .intern_atom(true, b"application/x-new-0-0")
            .map_err(|error| error.to_string())?
            .reply()
            .map_err(|error| error.to_string())?
            .atom;
        offered
            .contains(&known)
            .then_some(())
            .ok_or("a type X11 knows is not offered".to_owned())
    });
}

/// A Wayland program with the focus clears the clipboard that an X11 program owns: that program
/// is told it lost it, no one owns it in X11, and the next X11 copy reaches Wayland as before.
#[test]
fn an_x11_copy_cleared_on_waylands_side_is_lost_in_x11() {
    let mut seat = X11Seat::new("text-x11-cleared", &[at_1_5()], ClockMode::Real, off());
    let mut wl = SelectionClient::connect_to(&mut seat.compositor, seat.seat);
    open_wayland_window(&mut seat, &mut wl);
    let mut client = seat.client();
    for _ in 0..2 {
        let (back, owner) = step_pumping(&mut seat.compositor, client, pump, |client| {
            let atoms = atoms_of(client);
            let owner = take_selection(client, atoms.CLIPBOARD)?;
            let request = next_request(client, owner)?;
            client
                .connection
                .change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    request.property,
                    AtomEnum::ATOM,
                    &[atoms.UTF8_STRING],
                )
                .map_err(|error| error.to_string())?;
            notify(client, &request, request.property)?;
            Ok(owner)
        });
        wait(
            &mut seat.compositor,
            "the X11 copy is offered",
            |compositor| {
                pump(compositor);
                wl.read_events();
                last_offer(&wl, clipboard)
            },
        );

        wl.clear_clipboard(wl.enter_serial());
        wl.roundtrip(&mut seat.compositor);
        assert_eq!(last_offer(&wl, clipboard), None);
        let (back, ()) = step_pumping(&mut seat.compositor, back, pump, move |client| {
            client.wait_for(
                "the owner is told",
                |event| matches!(event, Event::SelectionClear(lost) if lost.owner == owner),
            )?;
            let selection = atoms_of(client).CLIPBOARD;
            owner_becomes(client, selection, false)?;
            client.connection.flush().map_err(|error| error.to_string())
        });
        client = back;
    }
}

/// A Wayland program clears the clipboard an X11 program owns while another X11 program copies,
/// Yuna not told yet: the clear is of the first copy, and the second stays, in X11 and in Wayland.
#[test]
fn a_clear_that_crosses_a_newer_x11_copy_leaves_it() {
    let mut seat = X11Seat::new("text-x11-crossed", &[at_1_5()], ClockMode::Real, off());
    let mut wl = SelectionClient::connect_to(&mut seat.compositor, seat.seat);
    open_wayland_window(&mut seat, &mut wl);
    let client = seat.client();
    let offer = |client: &mut X11Client, owner: Window| {
        let atoms = atoms_of(client);
        let request = next_request(client, owner)?;
        client
            .connection
            .change_property32(
                PropMode::REPLACE,
                request.requestor,
                request.property,
                AtomEnum::ATOM,
                &[atoms.UTF8_STRING],
            )
            .map_err(|error| error.to_string())?;
        notify(client, &request, request.property)
    };
    let (mut client, first) = step_pumping(&mut seat.compositor, client, pump, move |client| {
        let clipboard = atoms_of(client).CLIPBOARD;
        let owner = take_selection(client, clipboard)?;
        offer(client, owner)?;
        Ok(owner)
    });
    wait(
        &mut seat.compositor,
        "the first copy is offered",
        |compositor| {
            pump(compositor);
            wl.read_events();
            last_offer(&wl, clipboard)
        },
    );

    // Yuna's loop does not run here: its manager, a thread of its own, knows of the second copy
    // once it asks for its types, while Yuna still holds the first.
    let selection = atoms_of(&client).CLIPBOARD;
    let second = take_selection(&mut client, selection).expect("the second copy");
    let request = next_request(&mut client, second).expect("the manager asks for its types");
    wl.clear_clipboard(wl.enter_serial());
    wl.roundtrip(&mut seat.compositor);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let atoms = atoms_of(&client);
    client
        .connection
        .change_property32(
            PropMode::REPLACE,
            request.requestor,
            request.property,
            AtomEnum::ATOM,
            &[atoms.UTF8_STRING],
        )
        .expect("the types");
    notify(&client, &request, request.property).expect("the answer");
    wait(
        &mut seat.compositor,
        "the second copy is offered",
        |compositor| {
            pump(compositor);
            wl.read_events();
            last_offer(&wl, clipboard)
        },
    );
    let owner = crate::x11_selections::owner_of(&client, selection).expect("the owner");
    assert_eq!((owner, owner == first), (second, false));
}
