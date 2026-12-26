//! The rest of the net under the seat's rewrite (`input_net.rs`, whose scene and helpers these
//! stories use): behaviours of today's seat that no other story, no trace and no test of WLCS
//! held, found by changing Smithay's seat and Yuna's input one behaviour at a time and running them
//! all.

use std::os::unix::fs::FileExt;
use std::time::Duration;

use wayland_client::protocol::{wl_pointer, wl_seat};
use yuna::{
    BUTTON_LEFT, ClockMode, Compositor, Config, InputKind, KeyboardLayout, MAX_HELD_KEYS,
    OWNER_SEAT, OutputMode, PageLimits,
};
use yuna_types::WindowId;

use crate::BLUE;
use crate::client::{Parent, Placement};
use crate::input_client::{InputClient, InputEvent, Shape};
use crate::input_net::{
    KEY_A, KEY_Q, NOTHING, NOWHERE, SEAT, Scene, grabbing_menu, menu, press_serial,
};
use crate::seats::{open, settle, windows_of};
use crate::virtual_input_client::{KEYMAP_FORMAT_XKB_V1, VirtualDriver};

const KEY_LEFT_CTRL: u32 = 29;
/// XKB's masks of the modifiers.
const SHIFT: u32 = 1;
const CAPS_LOCK: u32 = 2;

impl Scene {
    /// A program with a floating window, its corner at (100, 50) of the output.
    fn floating_program(&mut self) -> (InputClient, WindowId) {
        self.compositor
            .set_seat_opens_floating(self.seat, true)
            .expect("the seat opens windows floating");
        let (program, window) = self.program();
        self.compositor
            .place_window(window, 100.0, 50.0)
            .expect("the window is placed");
        settle(&mut self.compositor);
        (program, window)
    }

    /// Changes the seat's layout to `layout`, whose groups Alt and Shift switch.
    fn use_layout(&mut self, layout: &str) {
        let layout = KeyboardLayout {
            layout: layout.to_owned(),
            variant: String::new(),
            options: "grp:alt_shift_toggle".to_owned(),
        };
        self.compositor
            .set_keyboard_layout(self.seat, layout)
            .expect("the layout changes");
    }

    fn tap(&mut self, combination: &str) {
        self.compositor
            .tap_keys(self.seat, combination)
            .expect("a tap");
    }

    /// Presses and releases the key of Q in `us`, and says what `program` typed with it.
    fn type_q(&mut self, program: &mut InputClient) -> String {
        self.key(KEY_Q, true);
        self.key(KEY_Q, false);
        program.roundtrip(&mut self.compositor);
        std::mem::take(&mut program.state.typed)
    }
}

/// A menu of 60 × 40 that the menu `parent` of `program` asks for, not drawn, with a grab taken
/// with `serial`.
fn ask_submenu(scene: &mut Scene, program: &mut InputClient, parent: usize, serial: u32) -> usize {
    let placement = Placement::below_right((60, 40), (20, 20, 1, 1));
    let nested = program
        .client
        .create_popup(Parent::Popup(parent), placement);
    let seat = program.wl_seat(SEAT);
    program.client.grab_popup_on(nested, &seat, serial);
    program.client.commit_popup(nested);
    program.roundtrip(&mut scene.compositor);
    nested
}

/// The menu [`ask_submenu`] asks for, drawn.
fn submenu(scene: &mut Scene, program: &mut InputClient, parent: usize, serial: u32) -> usize {
    let nested = ask_submenu(scene, program, parent, serial);
    program.client.ack_popup(nested);
    program.client.attach_popup(nested, 60, 40, BLUE);
    program.client.commit_popup(nested);
    program.roundtrip(&mut scene.compositor);
    nested
}

// The cursor.

/// The pointer crosses from a window whose program asked a cursor straight onto another's: the
/// cursor is the default again, until that one asks its own.
#[test]
fn a_cursor_does_not_follow_the_pointer_to_another_window() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (_second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    first.roundtrip(&mut scene.compositor);
    first.set_cursor_shape(first.pointer_enter_serial(), Shape::Text);
    first.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "text");
    assert_eq!(
        scene.move_to(scene.place(two, (0.0, 0.0))).cursor,
        "default"
    );
}

/// A program hides the cursor over its window, as a film or a terminal being typed in does, and
/// draws its own from a surface.
#[test]
fn a_program_hides_the_cursor_or_draws_its_own() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    program.roundtrip(&mut scene.compositor);
    let entered = program.pointer_enter_serial();
    program.set_cursor(entered, None);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "hidden");
    let image = program.client.bare_surface();
    program.set_cursor(entered, Some(&image));
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "surface");
}

/// A cursor shape the protocol does not know changes nothing, where cursor-shape-v1 has its
/// program ended with an error. M2.12e.
#[test]
fn an_unknown_cursor_shape_is_ignored() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    program.roundtrip(&mut scene.compositor);
    let entered = program.pointer_enter_serial();
    program.set_cursor_shape(entered, Shape::Text);
    program.set_cursor_shape_numbered(entered, 999);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "text");
}

/// During a drag, no window has the pointer, and its source's program sets the cursor, whatever
/// the serial, to show what a drop would do; the program under the drag does not. That cursor
/// stays after the drop until the program under it asks its own.
#[test]
fn a_drags_source_sets_the_cursor() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(two, (0.0, 0.0)));
    second.roundtrip(&mut scene.compositor);
    let of_second = second.pointer_enter_serial();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let origin = first.client.window(0).surface.clone();
    first.start_drag(&origin, serial);
    first.roundtrip(&mut scene.compositor);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    first.set_cursor_shape(serial, Shape::NoDrop);
    first.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "no-drop");
    second.set_cursor_shape(of_second, Shape::Text);
    second.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "no-drop");
    assert_eq!(scene.button(BUTTON_LEFT, false).cursor, "no-drop");
    second.roundtrip(&mut scene.compositor);
    second.set_cursor_shape(second.pointer_enter_serial(), Shape::Text);
    second.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).cursor, "text");
}

// The pointer, and a button held.

/// A pointer that never moved is nowhere: a window put over the layout's corner, where `yuna mcp`,
/// which has no output of the owner's, has its first agent's output, is entered at the first
/// move alone.
#[test]
fn a_pointer_that_never_moved_is_nowhere() {
    let mut compositor = Compositor::new(Config {
        clock: ClockMode::Manual,
        listen: false,
        outputs: Vec::new(),
        ..crate::checked()
    })
    .expect("the compositor starts");
    let seat = compositor.add_seat().expect("a seat");
    let mode = OutputMode::new(1920, 1080, 60.0, 1.0).expect("a mode");
    let output = compositor.add_output(seat, mode).expect("an output");
    let mut scene = Scene {
        compositor,
        seat,
        output,
    };
    let (mut program, window) = scene.floating_program();
    scene
        .compositor
        .place_window(window, 0.0, 0.0)
        .expect("the window is placed");
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), NOTHING);
    assert_eq!(scene.compositor.pointer(seat).window, None);
    assert_eq!(scene.move_to((0.0, 0.0)).window, Some(window));
}

/// The wheel turned while a button is held scrolls the window pressed, wherever the pointer is.
#[test]
fn a_wheel_turned_while_a_button_is_held_scrolls_the_window_pressed() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.forget(&mut [&mut first, &mut second]);
    scene
        .compositor
        .pointer_scroll(scene.seat, 0.0, 1.0)
        .expect("a scroll");
    assert_eq!(
        scene.lines(&mut first),
        [
            "from a wheel",
            "wheel down 120/120",
            "scroll down 15",
            "frame"
        ]
    );
    assert_eq!(scene.lines(&mut second), NOTHING);
}

/// A floating window that moves while its button is held: its program is told where the pointer
/// is in it at once, though the pointer did not move, and from its new place at the next motion.
/// Moved from under the pointer, it is told places from where it was: Smithay's grab follows the
/// window only while the pointer is over it. M2.12e.
#[test]
fn a_window_that_moves_under_a_held_button_is_told_its_place_in_it() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.floating_program();
    scene.move_to((130.0, 90.0));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    scene.forget(&mut [&mut program]);
    scene
        .compositor
        .place_window(window, 105.0, 55.0)
        .expect("the window is placed");
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), ["motion 25,35", "frame"]);
    scene.move_to((131.0, 90.0));
    assert_eq!(scene.lines(&mut program), ["motion 26,35", "frame"]);

    scene
        .compositor
        .place_window(window, 805.0, 555.0)
        .expect("the window is placed");
    settle(&mut scene.compositor);
    // The pointer is at (-674, -465) of the window now.
    assert_eq!(scene.lines(&mut program), ["motion 26,35", "frame"]);
    scene.move_to((132.0, 90.0));
    assert_eq!(scene.lines(&mut program), ["motion 27,35", "frame"]);
}

/// A program dies while its button is held: nothing holds the pointer any more, the window that
/// takes the place is entered, and is told the release of a press it was not told.
#[test]
fn a_program_that_dies_frees_the_pointer_its_button_held() {
    let mut scene = Scene::new();
    let (first, one) = scene.program();
    let (mut second, _) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    scene.lines(&mut second);
    drop(first);
    scene
        .compositor
        .dispatch(None)
        .expect("Yuna reads that it left");
    settle(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut second),
        [
            "keyboard on window 0 holding []",
            "modifiers 0",
            "enter window 0 at 10,10",
            "frame",
        ]
    );
    let two = windows_of(&scene.compositor, scene.seat)[0];
    scene.move_to(scene.place(two, (3.0, 0.0)));
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut second),
        ["motion 13,10", "frame", "release left", "frame"]
    );
}

/// The agent and a virtual pointer hold one button: the first to let it go releases it for both,
/// and the other's release is refused, where a key held by two devices is held until both let it
/// go. M2.12e.
#[test]
fn a_button_held_twice_is_released_by_the_first() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    driver.roundtrip(&mut scene.compositor);
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.forget(&mut [&mut program]);
    driver.button(pointer, BUTTON_LEFT, true);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), NOTHING);
    driver.button(pointer, BUTTON_LEFT, false);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), ["release left", "frame"]);
    assert_eq!(
        scene.compositor.pointer(scene.seat).buttons,
        Vec::<u32>::new()
    );
    scene
        .compositor
        .pointer_button(scene.seat, BUTTON_LEFT, false)
        .expect_err("the agent's button is held no more");
}

/// While a button is held outside its window, Yuna describes the pointer as in that window, at
/// its place in the window under it, or at none: not the place the program is told. M2.12e.
#[test]
fn a_pointer_held_outside_its_window_is_described_in_another() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (_second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    scene.forget(&mut [&mut first]);
    let over = scene.move_to(scene.place(two, (0.0, 0.0)));
    assert_eq!(over.window, Some(one));
    assert_eq!(over.surface_position, Some((10.0, 10.0)));
    assert_eq!(scene.lines(&mut first), ["motion 426,10", "frame"]);
    let nowhere = scene.move_to(NOWHERE);
    assert_eq!(nowhere.window, Some(one));
    assert_eq!(nowhere.surface_position, None);
    assert_eq!(scene.lines(&mut first), ["motion 1884,1054", "frame"]);
}

// Scrolls.

/// A finger on a touchpad scrolls both ways, told in one frame once the driver ends it, and its
/// lift stops each axis; the agent's own wheel says it is one.
#[test]
fn a_finger_scrolls_then_stops_in_a_frame_each() {
    use wl_pointer::{Axis, AxisSource};
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    scene.forget(&mut [&mut program]);
    driver.axis_source(pointer, AxisSource::Finger);
    driver.scroll(pointer, Axis::VerticalScroll, 5.5);
    driver.scroll(pointer, Axis::HorizontalScroll, -2.0);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), NOTHING, "until its frame");
    driver.frame(pointer);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut program),
        [
            "from a finger",
            "scroll across -2",
            "scroll down 5.5",
            "frame"
        ]
    );
    driver.axis_source(pointer, AxisSource::Finger);
    driver.stop_scrolling(pointer, Axis::VerticalScroll);
    driver.stop_scrolling(pointer, Axis::HorizontalScroll);
    driver.frame(pointer);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut program),
        ["from a finger", "stop across", "stop down", "frame"]
    );
    scene
        .compositor
        .pointer_scroll(scene.seat, 0.0, 1.0)
        .expect("a scroll");
    assert_eq!(
        scene.lines(&mut program),
        [
            "from a wheel",
            "wheel down 120/120",
            "scroll down 15",
            "frame"
        ]
    );
}

/// The part of a step an older program was not told goes when the pointer leaves its window, and
/// when a finger stops there: neither counts towards the next whole step. Steps across are told
/// as those down are.
#[test]
fn an_older_programs_part_of_a_step_goes_with_the_pointer() {
    use wl_pointer::{Axis, AxisSource};
    let mut scene = Scene::new();
    let mut program = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, 7);
    let window = scene.window(&mut program);
    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    scene.move_to(scene.place(window, (0.0, 0.0)));
    let scroll = |scene: &mut Scene, dx: f64, dy: f64| {
        scene
            .compositor
            .pointer_scroll(scene.seat, dx, dy)
            .expect("a scroll");
    };
    scroll(&mut scene, 0.75, 0.75);
    scene.move_to(NOWHERE);
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.forget(&mut [&mut program]);
    scroll(&mut scene, 0.75, 0.75);
    assert_eq!(
        scene.lines(&mut program),
        [
            "from a wheel",
            "scroll across 11.25",
            "scroll down 11.25",
            "frame"
        ]
    );
    driver.axis_source(pointer, AxisSource::Finger);
    driver.stop_scrolling(pointer, Axis::VerticalScroll);
    driver.stop_scrolling(pointer, Axis::HorizontalScroll);
    driver.frame(pointer);
    driver.roundtrip(&mut scene.compositor);
    scene.forget(&mut [&mut program]);
    scroll(&mut scene, 0.75, 0.75);
    assert_eq!(
        scene.lines(&mut program),
        [
            "from a wheel",
            "scroll across 11.25",
            "scroll down 11.25",
            "frame"
        ]
    );
    scroll(&mut scene, 1.25, 0.0);
    assert_eq!(
        scene.lines(&mut program),
        [
            "from a wheel",
            "wheel across 2",
            "scroll across 18.75",
            "frame"
        ]
    );
}

/// Two pointers of one older program, as a toolkit and the library that draws its frame take,
/// share the parts of a step: at each half step the first is told no step, the second a whole
/// one. Each should be told one step in two halves. M2.12e.
#[test]
fn two_older_pointers_of_a_program_share_the_parts_of_a_step() {
    let mut scene = Scene::new();
    let mut program = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, 7);
    let window = scene.window(&mut program);
    scene.move_to(scene.place(window, (0.0, 0.0)));
    program.take_pointer_and_keyboard_again();
    scene.forget(&mut [&mut program]);
    for _ in 0..2 {
        scene
            .compositor
            .pointer_scroll(scene.seat, 0.0, 0.5)
            .expect("a scroll");
        assert_eq!(
            scene.lines(&mut program),
            [
                "from a wheel",
                "scroll down 7.5",
                "from a wheel",
                "wheel down 1",
                "scroll down 7.5",
                "frame",
                "frame",
            ]
        );
    }
}

/// A tilted wheel says so from version 6 on, and is a wheel for a program older than that; from
/// version 9 on, each axis says which way the content goes.
#[test]
fn a_scroll_says_what_each_version_of_a_program_knows() {
    use wl_pointer::{Axis, AxisSource};
    for (version, expected) in [
        (5, vec!["from a wheel", "scroll across 3", "frame"]),
        (6, vec!["from a wheeltilt", "scroll across 3", "frame"]),
        (
            9,
            vec![
                "from a wheeltilt",
                "with across",
                "scroll across 3",
                "frame",
            ],
        ),
    ] {
        let mut scene = Scene::new();
        let mut program = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, version);
        let window = scene.window(&mut program);
        scene.move_to(scene.place(window, (0.0, 0.0)));
        let mut driver = scene.driver();
        let pointer = driver.add_pointer(None);
        scene.forget(&mut [&mut program]);
        driver.axis_source(pointer, AxisSource::WheelTilt);
        driver.scroll(pointer, Axis::HorizontalScroll, 3.0);
        driver.frame(pointer);
        driver.roundtrip(&mut scene.compositor);
        assert_eq!(scene.lines(&mut program), expected, "version {version}");
    }
}

// Virtual devices.

/// On a seat of two outputs, a virtual pointer's absolute motion spans both, or the one its
/// device names; a relative motion goes from one to the other.
#[test]
fn a_virtual_pointer_spans_its_seats_outputs() {
    let mut scene = Scene::new();
    let mode = OutputMode::new(1920, 1080, 60.0, 1.0).expect("a mode");
    let right = scene
        .compositor
        .add_output(scene.seat, mode)
        .expect("a second output");
    settle(&mut scene.compositor);
    let mut driver = scene.driver();
    let at = |scene: &Scene| {
        let pointer = scene.compositor.pointer(scene.seat);
        (pointer.output, pointer.x, pointer.y)
    };
    let both = driver.add_pointer(None);
    driver.move_to(both, (3, 1), (4, 2));
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(at(&scene), (Some(right), 960.0, 540.0));
    driver.move_to(both, (1, 1), (4, 2));
    driver.move_by(both, 1000.0, 0.0);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(at(&scene), (Some(right), 40.0, 540.0));

    let name = scene
        .compositor
        .output_descriptions()
        .into_iter()
        .find(|output| output.id == right)
        .expect("the second output")
        .name;
    let output = driver.client.output(&name);
    let one = driver.add_pointer_on(&output);
    driver.move_to(one, (1, 1), (4, 2));
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(at(&scene), (Some(right), 480.0, 540.0));
}

/// What breaks a protocol, after the interface and the code of the error it is to raise.
type Breaks = (&'static str, u32, fn(&mut VirtualDriver));

/// A driver that breaks the devices' protocols is ended with the error each names: an axis or a
/// scroll's source the protocol does not know, a key or modifiers before a keymap; and a program
/// that takes a touch or a pointer its seat does not have.
#[test]
fn a_driver_that_breaks_the_devices_protocols_is_told_how() {
    let mut scene = Scene::new();
    let breaks: [Breaks; 4] = [
        ("zwlr_virtual_pointer_v1", 0, |driver| {
            let pointer = driver.add_pointer(None);
            driver.scroll_along(pointer, 7);
        }),
        ("zwlr_virtual_pointer_v1", 1, |driver| {
            let pointer = driver.add_pointer(None);
            driver.axis_source_numbered(pointer, 7);
        }),
        ("zwp_virtual_keyboard_v1", 0, |driver| {
            let keyboard = driver.add_keyboard_before_its_keymap(SEAT);
            driver.key(keyboard, KEY_A, true);
        }),
        ("zwp_virtual_keyboard_v1", 0, |driver| {
            let keyboard = driver.add_keyboard_before_its_keymap(SEAT);
            driver.modifiers(keyboard, SHIFT, 0, 0);
        }),
    ];
    for (index, (interface, code, breaks)) in breaks.into_iter().enumerate() {
        let mut driver = scene.driver();
        breaks(&mut driver);
        let error = driver.client.protocol_error(&mut scene.compositor);
        assert_eq!(
            (error.interface.as_str(), error.code),
            (interface, code),
            "{index}"
        );
    }

    let mut program = InputClient::connect(&mut scene.compositor, scene.seat, SEAT);
    program.take_touch(SEAT);
    let error = program.client.protocol_error(&mut scene.compositor);
    let missing = wl_seat::Error::MissingCapability as u32;
    assert_eq!((error.interface.as_str(), error.code), ("wl_seat", missing));

    let mut program = InputClient::connect(&mut scene.compositor, OWNER_SEAT, "seat0");
    program.take_pointer("seat0");
    let error = program.client.protocol_error(&mut scene.compositor);
    assert_eq!((error.interface.as_str(), error.code), ("wl_seat", missing));
}

/// A keymap that says nothing XKB reads is refused: an empty one, bytes that are no text, a text
/// that is no keymap, a format the protocol does not know. Its keyboard keeps the keymap it had;
/// one that had none is ended at its next key, as before any keymap.
#[test]
fn a_keymap_that_is_none_is_refused() {
    let keymaps: [(u32, &[u8]); 4] = [
        (KEYMAP_FORMAT_XKB_V1, b""),
        (KEYMAP_FORMAT_XKB_V1, b"\xff\xfe\0"),
        (KEYMAP_FORMAT_XKB_V1, b"no keymap\0"),
        (7, b"xkb_keymap {};\0"),
    ];
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    for (index, (format, bytes)) in keymaps.into_iter().enumerate() {
        let mut driver = scene.driver();
        let french = driver.add_keyboard(SEAT, "fr");
        driver.send_keymap(french, format, bytes);
        driver.key(french, KEY_Q, true);
        driver.key(french, KEY_Q, false);
        driver.roundtrip(&mut scene.compositor);
        let none = driver.add_keyboard_before_its_keymap(SEAT);
        driver.send_keymap(none, format, bytes);
        driver.key(none, KEY_Q, true);
        let error = driver.client.protocol_error(&mut scene.compositor);
        assert_eq!(
            (error.interface.as_str(), error.code),
            ("zwp_virtual_keyboard_v1", 0),
            "{index}"
        );
        program.roundtrip(&mut scene.compositor);
        assert_eq!(std::mem::take(&mut program.state.typed), "a", "{index}");
    }
}

/// The devices' numbers at their ends: a place in no extent moves nothing, two billion steps of a
/// wheel are the most a step can say, and a key past every keymap presses nothing.
#[test]
fn a_devices_numbers_at_their_ends_are_taken_as_they_can_be() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.forget(&mut [&mut program]);
    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    let keyboard = driver.add_keyboard_without_keymap(SEAT);
    let mut told = |scene: &mut Scene, act: &dyn Fn(&VirtualDriver)| {
        act(&driver);
        driver.roundtrip(&mut scene.compositor);
        scene.lines(&mut program)
    };
    assert_eq!(
        told(&mut scene, &|driver| driver.move_to(
            pointer,
            (1, 1),
            (0, 0)
        )),
        NOTHING
    );
    assert_eq!(
        told(&mut scene, &|driver| driver.key(keyboard, u32::MAX, true)),
        NOTHING
    );
    for (notches, steps, scrolled) in [
        (i32::MAX, i32::MAX, "8388607.99609375"),
        (i32::MIN, i32::MIN, "-8388608"),
    ] {
        assert_eq!(
            told(&mut scene, &|driver| driver.wheel(pointer, notches)),
            [
                "from a wheel".to_owned(),
                format!("wheel down {steps}/120"),
                format!("scroll down {scrolled}"),
                "frame".to_owned(),
            ]
        );
    }
}

/// A program that takes its keyboard while a virtual keyboard's keymap is in use is sent that
/// keymap, and reads its next keys as the others do.
#[test]
fn a_keyboard_taken_late_is_sent_the_keymap_in_use() {
    let mut scene = Scene::new();
    let (mut first, _) = scene.program();
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "fr");
    let mut type_q = |scene: &mut Scene, program: &mut InputClient| {
        driver.key(keyboard, KEY_Q, true);
        driver.key(keyboard, KEY_Q, false);
        driver.roundtrip(&mut scene.compositor);
        program.roundtrip(&mut scene.compositor);
        std::mem::take(&mut program.state.typed)
    };
    assert_eq!(type_q(&mut scene, &mut first), "a");
    let (mut second, _) = scene.program();
    assert_eq!(second.keymap_layouts(), ["French"]);
    assert_eq!(type_q(&mut scene, &mut second), "a");
}

/// A virtual keyboard without a keymap of its own locks the seat's second group, then goes: the
/// seat's own keys stay in that group, a `q` typed as a French `a`, where the modifiers it locks go
/// with it (`virtual_input.rs`). M2.12e.
#[test]
fn a_virtual_keyboards_group_outlives_it() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.use_layout("us,fr");
    assert_eq!(scene.type_q(&mut program), "q");
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard_without_keymap(SEAT);
    driver.lock_group(keyboard, 1);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.type_q(&mut program), "a", "a French Q");
    driver.destroy_keyboard(keyboard);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.type_q(&mut program), "a", "once it went");
}

/// A keymap starts in its first group, whichever was in effect: a virtual keyboard's, and the
/// seat's at a change of its layout. The seat's own starts there again too once a virtual keyboard
/// typed with another: the group the agent locked is lost, where a state for each keymap keeps it
/// (ADR-0224). M2.12e.
#[test]
fn a_keymap_starts_in_its_first_group() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.use_layout("us,fr");
    scene.tap("alt+shift");
    assert_eq!(scene.type_q(&mut program), "a", "French locked");
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "us,fr");
    driver.key(keyboard, KEY_Q, true);
    driver.key(keyboard, KEY_Q, false);
    driver.roundtrip(&mut scene.compositor);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(std::mem::take(&mut program.state.typed), "q", "its own");
    assert_eq!(scene.type_q(&mut program), "q", "the seat's, back");

    scene.tap("alt+shift");
    assert_eq!(scene.type_q(&mut program), "a");
    scene.use_layout("us,ru");
    assert_eq!(scene.type_q(&mut program), "q", "a new layout's");
}

/// Text typed beside a virtual keyboard's Caps Lock comes out as written, whether that keyboard has
/// the seat's keymap or another.
#[test]
fn text_is_typed_as_written_beside_a_virtual_keyboards_caps_lock() {
    for layout in ["us", "fr"] {
        let mut scene = Scene::new();
        let (mut program, _) = scene.program();
        let mut driver = scene.driver();
        let keyboard = driver.add_keyboard(SEAT, layout);
        driver.modifiers(keyboard, 0, 0, CAPS_LOCK);
        driver.roundtrip(&mut scene.compositor);
        scene.compositor.type_text(scene.seat, "aA").expect("typed");
        program.roundtrip(&mut scene.compositor);
        assert_eq!(program.state.typed, "aA", "beside a keyboard in {layout}");
    }
}

/// A virtual keyboard that goes takes the modifiers it set, and leaves those of the keys held.
#[test]
fn a_virtual_keyboard_that_goes_leaves_the_agents_ctrl() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard_without_keymap(SEAT);
    driver.modifiers(keyboard, SHIFT, 0, 0);
    driver.roundtrip(&mut scene.compositor);
    scene.key(KEY_LEFT_CTRL, true);
    driver.destroy_keyboard(keyboard);
    driver.roundtrip(&mut scene.compositor);
    scene.key(KEY_LEFT_CTRL, false);
    assert_eq!(
        scene.lines(&mut program),
        [
            "modifiers 1",
            "press key 29",
            "modifiers 5",
            "modifiers 4",
            "release key 29",
            "modifiers 0",
        ]
    );
}

/// A virtual keyboard latches Shift and locks its second group: the program reads the next keys
/// so.
#[test]
fn a_virtual_keyboards_latch_and_group_reach_the_program() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "us,fr");
    driver.modifiers(keyboard, 0, SHIFT, 0);
    driver.key(keyboard, KEY_A, true);
    driver.key(keyboard, KEY_A, false);
    driver.roundtrip(&mut scene.compositor);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(program.state.typed, "A");
    driver.lock_group(keyboard, 1);
    driver.key(keyboard, KEY_Q, true);
    driver.key(keyboard, KEY_Q, false);
    driver.roundtrip(&mut scene.compositor);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(program.state.typed, "Aa", "a French Q");
}

// The keyboard.

/// A key pressed while no window has the keyboard is told held to the window that takes it, then its
/// release.
#[test]
fn a_key_held_with_no_window_is_told_to_the_next() {
    let mut scene = Scene::new();
    scene.key(KEY_A, true);
    let mut program = InputClient::connect(&mut scene.compositor, scene.seat, SEAT);
    open(&mut program, &mut scene.compositor);
    settle(&mut scene.compositor);
    scene.key(KEY_A, false);
    assert_eq!(
        scene.lines(&mut program),
        [
            "keymap",
            "keyboard on window 0 holding [30]",
            "modifiers 0",
            "release key 30",
        ]
    );
}

/// A key is named in the group in effect first: `a` is on French's own key once French is locked.
#[test]
fn a_tap_names_its_key_in_the_group_in_effect() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.use_layout("us,fr");
    scene.tap("alt+shift");
    scene.forget(&mut [&mut program]);
    scene.tap("a");
    assert_eq!(
        scene.lines(&mut program),
        ["press key 16", "release key 16"]
    );
    assert_eq!(program.state.typed, "a");
}

/// `a` held on two keys, on its own in `us` and on French's: a release of `a` lets the lowest go,
/// then the other.
#[test]
fn a_name_held_on_two_keys_lets_the_lowest_go_first() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.use_layout("us,fr");
    let mut a = |scene: &mut Scene, pressed: bool| {
        scene.forget(&mut [&mut program]);
        let done = scene.compositor.key(scene.seat, "a", pressed);
        done.expect("a key");
        scene.lines(&mut program)
    };
    assert_eq!(a(&mut scene, true), ["press key 30"]);
    scene.tap("alt+shift");
    assert_eq!(a(&mut scene, true), ["press key 16"]);
    assert_eq!(a(&mut scene, false), ["release key 16"]);
    assert_eq!(a(&mut scene, false), ["release key 30"]);
}

/// Typing that a key refused stops midway, the seat holding all it may, locks the group it started
/// in again: Caps Lock reaches Russian and types `ф`, `Ф` needs Shift besides.
#[test]
fn typing_stopped_midway_locks_its_group_again() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let layout = KeyboardLayout {
        layout: "us,ru".to_owned(),
        variant: String::new(),
        options: "grp:caps_toggle".to_owned(),
    };
    scene
        .compositor
        .set_keyboard_layout(scene.seat, layout)
        .expect("the layout changes");
    // Every key up to F10 but those the text and its check press, and the modifiers.
    let others =
        (1..=68).filter(|key| ![KEY_Q, KEY_LEFT_CTRL, KEY_A, 42, 54, 56, 58].contains(key));
    let mut held = 0;
    for key in others.chain([71, 72]) {
        scene.key(key, true);
        held += 1;
    }
    assert_eq!(held, MAX_HELD_KEYS - 1);
    program.roundtrip(&mut scene.compositor);
    program.state.typed.clear();
    let typed = scene.compositor.type_text(scene.seat, "фФ");
    assert!(typed.is_err());
    program.roundtrip(&mut scene.compositor);
    assert_eq!(std::mem::take(&mut program.state.typed), "ф");
    assert_eq!(scene.type_q(&mut program), "q", "in `us` again");
}

/// The keys of a long text are sent as they are typed, not kept for the end of Yuna's turn: what
/// waits in Yuna for a program does not grow with the text (ADR-0147).
#[test]
fn a_long_texts_keys_are_sent_as_they_are_typed() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let text = "a".repeat(100);
    scene
        .compositor
        .type_text(scene.seat, &text)
        .expect("typed");
    program.read_events();
    let read = program.state.typed.len();
    assert!(read > 80, "{read} characters read before the turn ends");
    program.roundtrip(&mut scene.compositor);
    assert_eq!(program.state.typed, text);
}

/// A tap that names a key twice or one held already, and a text with a character no key could
/// have, are refused with nothing pressed.
#[test]
fn a_tap_or_a_text_refused_presses_nothing() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.key(KEY_A, true);
    scene.forget(&mut [&mut program]);
    for combination in ["ctrl+ctrl", "ctrl+a"] {
        let tapped = scene.compositor.tap_keys(scene.seat, combination);
        assert!(tapped.is_err(), "{combination}");
    }
    assert!(scene.compositor.type_text(scene.seat, "b\0c").is_err());
    assert_eq!(scene.lines(&mut program), NOTHING);
}

/// A character no key types is told with no modifier, whatever is held, and the modifiers held are
/// told again after it: Ctrl held makes no shortcut of it.
#[test]
fn a_character_no_key_types_is_told_without_the_modifiers_held() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.key(KEY_LEFT_CTRL, true);
    scene.forget(&mut [&mut program]);
    scene.compositor.type_text(scene.seat, "É").expect("typed");
    assert_eq!(
        scene.lines(&mut program),
        [
            "keymap",
            "modifiers 0",
            "press key 1",
            "release key 1",
            "keymap",
            "modifiers 4",
        ]
    );
}

/// A program destroys the surface the keyboard is on, its window with it: it is told the keyboard
/// left.
#[test]
fn a_surface_destroyed_under_the_keyboard_is_left() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    program.client.close(0);
    program.client.destroy_surface(0);
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), ["keyboard off window 0"]);
}

/// The keymap's file is one for every program: none can write in it, and an older program, which
/// may map it to write, is sent a file of its own. What one does with its file reaches no other.
#[test]
fn a_program_cannot_change_the_keymap_another_reads() {
    let mut scene = Scene::new();
    for (version, its_own) in [(8, false), (6, true)] {
        let first = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, version);
        let file = first.state.keymap_file.as_ref().expect("a keymap's file");
        assert_eq!(file.write_at(&[0; 64], 0).is_ok(), its_own, "{version}");
        for version in [8, 6] {
            let second = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, version);
            assert_eq!(second.keymap_layouts(), ["English (US)"], "{version}");
        }
    }
}

/// A program asks a token with the serial of a key, then of a button, pressed in its window: each
/// moves the focus to the window it activates.
#[test]
fn a_token_asked_at_a_press_moves_the_focus() {
    let mut scene = Scene::new();
    let (mut program, one) = scene.program();
    let two = scene.window(&mut program);
    let seat = program.wl_seat(SEAT);
    scene.key(KEY_A, true);
    scene.key(KEY_A, false);
    program.roundtrip(&mut scene.compositor);
    let key = program.take_events().iter().find_map(|event| match event {
        InputEvent::Key {
            pressed: true,
            serial,
            ..
        } => Some(*serial),
        _ => None,
    });
    let key = key.expect("the key's press");
    let client = &mut program.client;
    let token = client.request_token_on(&mut scene.compositor, &seat, key, 1);
    client.activate(&token, 0);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.layout().focused(scene.seat), Some(one));

    settle(&mut scene.compositor);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.layout().focused(scene.seat), Some(two));
    let press = press_serial(&mut program);
    let client = &mut program.client;
    let token = client.request_token_on(&mut scene.compositor, &seat, press, 1);
    client.activate(&token, 0);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(scene.compositor.layout().focused(scene.seat), Some(one));
}

// Menus.

/// A menu opened by a press is entered, and its entry released on, while the button of the press
/// is still held: press, drag to the entry, release.
#[test]
fn a_menu_opened_by_a_press_is_entered_while_the_button_is_held() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    program.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut program);
    let popup = menu(&mut scene, &mut program, (20, 20), Some(serial));
    scene.forget(&mut [&mut program]);
    scene.move_to(scene.place(window, (15.0, 15.0)));
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut program),
        [
            "leave window 0",
            "frame",
            "enter popup 0 at 5,5",
            "frame",
            "release left",
            "frame",
        ]
    );
    assert!(!program.client.popup(popup).done, "its program closes it");
}

/// A press beside a menu that holds a grab, on its own program's window, reaches that window and
/// leaves the menu open: its program decides, as GTK's and Qt's do.
#[test]
fn a_press_on_a_menus_own_window_reaches_it_and_leaves_the_menu() {
    let mut scene = Scene::new();
    let (mut first, one, popup, _second, _) = grabbing_menu(&mut scene);
    scene.move_to(scene.place(one, (1.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut first),
        [
            "motion 11,10",
            "frame",
            "press left",
            "frame",
            "release left",
            "frame"
        ]
    );
    assert!(!first.client.popup(popup).done);
}

/// A press on another program's window closes a menu and the menu it opened, both told.
#[test]
fn a_press_elsewhere_closes_nested_menus_together() {
    let mut scene = Scene::new();
    let (mut first, one, popup, _second, two) = grabbing_menu(&mut scene);
    scene.move_to(scene.place(one, (15.0, 15.0)));
    scene.button(BUTTON_LEFT, true);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let nested = submenu(&mut scene, &mut first, popup, serial);
    scene.button(BUTTON_LEFT, false);
    assert!(!first.client.popup(popup).done && !first.client.popup(nested).done);
    scene.forget(&mut [&mut first]);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut first),
        [
            "leave popup 0",
            "frame",
            "keyboard off popup 1",
            "keyboard on window 0 holding []",
            "modifiers 0",
        ]
    );
    assert!(first.client.popup(nested).done && first.client.popup(popup).done);
}

/// A menu that its program closes while it holds a grab gives the pointer back: the window under
/// it, which it kept the pointer from, is entered at once, though the pointer does not move, and
/// clicked. The `frame` that should end that `enter` comes only with the next event. M2.12e.
#[test]
fn a_menu_closed_by_its_program_gives_the_pointer_back() {
    let mut scene = Scene::new();
    let (mut first, _, popup, mut second, two) = grabbing_menu(&mut scene);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.forget(&mut [&mut first, &mut second]);
    first.client.destroy_popup(popup);
    assert_eq!(
        scene.lines(&mut first),
        [
            "keyboard off popup 0",
            "keyboard on window 0 holding []",
            "modifiers 0",
        ]
    );
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut second), ["enter window 0 at 10,10"]);
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut second)[..4],
        ["press left", "frame", "release left", "frame"]
    );
}

/// The wheel turned over a menu that holds a grab scrolls it, and over another program's window
/// scrolls nothing.
#[test]
fn a_wheel_under_a_menus_grab_scrolls_its_program_alone() {
    let mut scene = Scene::new();
    let (mut first, one, popup, mut second, two) = grabbing_menu(&mut scene);
    let scroll = |scene: &mut Scene| {
        scene
            .compositor
            .pointer_scroll(scene.seat, 0.0, 1.0)
            .expect("a scroll");
    };
    scene.move_to(scene.place(one, (15.0, 15.0)));
    scene.forget(&mut [&mut first]);
    scroll(&mut scene);
    assert_eq!(
        scene.lines(&mut first),
        [
            "from a wheel",
            "wheel down 120/120",
            "scroll down 15",
            "frame"
        ]
    );
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.forget(&mut [&mut first, &mut second]);
    scroll(&mut scene);
    assert_eq!(scene.lines(&mut first), NOTHING);
    assert_eq!(scene.lines(&mut second), NOTHING);
    assert!(!first.client.popup(popup).done);
}

/// A window that opens while a menu holds a grab closes the menu and takes the keyboard.
#[test]
fn a_window_that_opens_closes_a_menu_and_takes_the_keyboard() {
    let mut scene = Scene::new();
    let (mut first, _, popup, _second, _) = grabbing_menu(&mut scene);
    let mut third = InputClient::connect(&mut scene.compositor, scene.seat, SEAT);
    open(&mut third, &mut scene.compositor);
    settle(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut third),
        ["keymap", "keyboard on window 0 holding []", "modifiers 0"]
    );
    // The pointer's motion where it is, without its `frame`, as when a menu closes itself.
    assert_eq!(
        scene.lines(&mut first),
        ["motion 10,10", "keyboard off popup 0"]
    );
    assert!(first.client.popup(popup).done);
}

/// A menu opened by a key takes its grab with that key press's serial, and its submenu, opened as
/// the pointer rests on its entry, with the menu's: another key was pressed since.
///
/// Two faults of today, both from the menu's old grab of the pointer, which lets the keyboard go
/// by its serial, the new grab's too: the keyboard goes back to the window on its way to the
/// submenu, and the submenu's own submenu, asked with the same serial, is refused, since no grab
/// has it any more. M2.12e.
#[test]
fn a_submenu_takes_its_grab_with_its_menus_serial() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.key(KEY_A, true);
    scene.key(KEY_A, false);
    program.roundtrip(&mut scene.compositor);
    let serial = program
        .take_events()
        .iter()
        .find_map(|event| match event {
            InputEvent::Key {
                pressed: true,
                serial,
                ..
            } => Some(*serial),
            _ => None,
        })
        .expect("the key's press");
    let popup = menu(&mut scene, &mut program, (20, 20), Some(serial));
    scene.key(KEY_Q, true);
    scene.key(KEY_Q, false);
    assert_eq!(
        scene.lines(&mut program),
        [
            "keyboard off window 0",
            "keyboard on popup 0 holding []",
            "modifiers 0",
            "press key 16",
            "release key 16",
        ]
    );
    let nested = submenu(&mut scene, &mut program, popup, serial);
    assert_eq!(
        scene.lines(&mut program),
        [
            "keyboard off popup 0",
            "keyboard on window 0 holding []",
            "modifiers 0",
            "keyboard off window 0",
            "keyboard on popup 1 holding []",
            "modifiers 0",
        ]
    );
    assert!(!program.client.popup(popup).done && !program.client.popup(nested).done);

    let third = ask_submenu(&mut scene, &mut program, nested, serial);
    assert!(program.client.popup(third).done, "refused");
    assert!(!program.client.popup(popup).done && !program.client.popup(nested).done);
}

/// A menu takes a grab over one that asked for none, as a menu opened from a panel that does not
/// hold the keyboard, where xdg-shell has its program ended with an error. M2.12e.
#[test]
fn a_menu_takes_a_grab_over_one_without() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    program.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut program);
    let panel = menu(&mut scene, &mut program, (20, 20), None);
    assert_eq!(scene.lines(&mut program), NOTHING);
    let nested = submenu(&mut scene, &mut program, panel, serial);
    assert_eq!(
        scene.lines(&mut program),
        [
            "keyboard off window 0",
            "keyboard on popup 1 holding []",
            "modifiers 0",
        ]
    );
    assert!(!program.client.popup(panel).done && !program.client.popup(nested).done);
}

// What an input is told with, and what is kept of it.

/// A drag's `enter` and its motions tell the place in the window under it.
#[test]
fn a_drag_tells_its_place_in_the_window_under_it() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let origin = first.client.window(0).surface.clone();
    first.start_drag(&origin, serial);
    first.roundtrip(&mut scene.compositor);
    scene.move_to(scene.place(two, (5.0, 7.0)));
    scene.move_to(scene.place(two, (6.5, 9.0)));
    second.roundtrip(&mut scene.compositor);
    let places: Vec<(f64, f64)> = second
        .take_events()
        .iter()
        .filter_map(|event| match event {
            InputEvent::DragEnter { x, y, .. } | InputEvent::DragMotion { x, y } => Some((*x, *y)),
            _ => None,
        })
        .collect();
    assert_eq!(places, [(15.0, 17.0), (16.5, 19.0)]);
    scene.button(BUTTON_LEFT, false);
}

/// Each event that carries a time carries the clock's when its input came: a motion, a press, a
/// scroll, a key and a drag's motion 5 ms apart are told so.
#[test]
fn each_input_is_told_with_the_time_it_came() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    let start = scene.place(window, (0.0, 0.0));
    scene.move_to(start);
    scene.forget(&mut [&mut program]);
    program.state.times.clear();
    let next = |scene: &mut Scene| {
        scene
            .compositor
            .advance(Duration::from_millis(5))
            .expect("the manual clock moves");
    };
    scene.move_to(scene.place(window, (1.0, 0.0)));
    next(&mut scene);
    scene
        .compositor
        .pointer_scroll(scene.seat, 0.0, 1.0)
        .expect("a scroll");
    next(&mut scene);
    scene.key(KEY_A, true);
    next(&mut scene);
    scene.key(KEY_A, false);
    next(&mut scene);
    scene.button(BUTTON_LEFT, true);
    program.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut program);
    let origin = program.client.window(0).surface.clone();
    program.start_drag(&origin, serial);
    program.roundtrip(&mut scene.compositor);
    next(&mut scene);
    scene.move_to(scene.place(window, (2.0, 0.0)));
    next(&mut scene);
    scene.move_to(scene.place(window, (3.0, 0.0)));
    program.roundtrip(&mut scene.compositor);
    let first = program.state.times[0];
    let after: Vec<u32> = program
        .state
        .times
        .iter()
        .map(|time| time - first)
        .collect();
    assert_eq!(after, [0, 5, 10, 15, 20, 30], "{:?}", program.state.events);
    scene.button(BUTTON_LEFT, false);
}

/// A scroll, text typed through a field and a virtual keyboard's modifiers are recorded with the
/// frame that follows them, as a motion, a button and a key are (`virtual_input.rs`).
#[test]
fn a_scroll_a_text_and_a_virtual_keyboards_modifiers_are_recorded() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    program.enable_text_field(true);
    program.roundtrip(&mut scene.compositor);
    let limits = PageLimits {
        frames: 64,
        records: 256,
    };
    let page = |scene: &Scene, since: u64| {
        scene
            .compositor
            .frames(scene.seat, scene.output, since, limits)
            .expect("the seat's output")
    };
    let before = page(&scene, u64::MAX).next;
    scene
        .compositor
        .pointer_scroll(scene.seat, 0.0, 1.0)
        .expect("a scroll");
    scene
        .compositor
        .type_text(scene.seat, "\u{1F980}")
        .expect("a text no key types");
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "us");
    driver.modifiers(keyboard, SHIFT, 0, 0);
    driver.roundtrip(&mut scene.compositor);
    // A frame of the output, to cover them.
    scene.compositor.rearrange();
    settle(&mut scene.compositor);
    let kinds: Vec<InputKind> = page(&scene, before)
        .inputs
        .iter()
        .map(|input| input.kind)
        .collect();
    // The crab is typed as a commit to the field, its end as another.
    assert_eq!(
        kinds,
        [
            InputKind::Scroll,
            InputKind::Text,
            InputKind::Text,
            InputKind::Modifiers,
        ]
    );
}
