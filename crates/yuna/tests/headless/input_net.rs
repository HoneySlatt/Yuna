//! The net under the seat's rewrite: what a program is told of the pointer, the keyboard, their
//! grabs, the drags and the virtual devices today, on Smithay's seat, event for event, where no
//! other test holds it. Yuna's own seat replaces Smithay's whole, at Stage 2a's M2.12e
//! ([ADR-0223](../../../../docs/adr/0223-the-seats-rules-a-pure-crate-and-one-input-chain.md)), and
//! passes these tests; a story that names a milestone holds what `docs/debt.md` says is wrong
//! today, and changes at that milestone, on purpose.
//!
//! One seat of an agent, `agent-2`, with one output of 1920 × 1080 at scale 1, as a Yuna has once
//! each serves one seat alone (M2.12c). A client's events are read as lines ([`told`]), so that a
//! story shows the whole conversation, its order and its frames included.

use std::time::Duration;

use wayland_client::protocol::wl_surface::WlSurface;
use yuna::{
    BUTTON_LEFT, BUTTON_RIGHT, CLIENT_BUFFER_BYTES, Compositor, OutputMode, PointerDescription,
};
use yuna_ipc::Event;
use yuna_types::{OutputId, PixelRect, SeatId, WindowId};

use crate::client::{Parent, Placement};
use crate::input_client::{DragSource, InputClient, InputEvent, Shape};
use crate::seats::{inside, open, settle, windows_of};
use crate::selection_client::SelectionClient;
use crate::virtual_input_client::VirtualDriver;
use crate::{RED, manual_compositor};

pub(crate) const SEAT: &str = "agent-2";
pub(crate) const EXTENT: (u32, u32) = (1920, 1080);
/// A place of the output that no window covers.
pub(crate) const NOWHERE: (f64, f64) = (1900.0, 1070.0);
/// What a program told nothing was told.
pub(crate) const NOTHING: [&str; 0] = [];
/// XKB's mask of Caps Lock.
const CAPS_LOCK: u32 = 2;
const GREEN: u32 = 0xFF_00_FF_00;

/// Linux's codes of the keys pressed.
const KEY_ESC: u32 = 1;
pub(crate) const KEY_Q: u32 = 16;
const KEY_LEFT_CTRL: u32 = 29;
pub(crate) const KEY_A: u32 = 30;

/// A Yuna with an agent's seat and its output.
pub(crate) struct Scene {
    pub(crate) compositor: Compositor,
    pub(crate) seat: SeatId,
    pub(crate) output: OutputId,
}

impl Scene {
    pub(crate) fn new() -> Scene {
        let mut compositor = manual_compositor();
        let seat = compositor.add_seat().expect("a seat");
        assert_eq!(seat, SeatId(2));
        let mode = OutputMode::new(1920, 1080, 60.0, 1.0).expect("a mode");
        let output = compositor.add_output(seat, mode).expect("an output");
        Scene {
            compositor,
            seat,
            output,
        }
    }

    /// A program with a drawn window, which takes the keyboard; what it was told is read.
    pub(crate) fn program(&mut self) -> (InputClient, WindowId) {
        let mut program = InputClient::connect(&mut self.compositor, self.seat, SEAT);
        let window = self.window(&mut program);
        (program, window)
    }

    /// Opens a drawn window of `program`, which takes the keyboard, and reads what it was told.
    pub(crate) fn window(&mut self, program: &mut InputClient) -> WindowId {
        open(program, &mut self.compositor);
        settle(&mut self.compositor);
        self.lines(program);
        *windows_of(&self.compositor, self.seat)
            .last()
            .expect("the window")
    }

    pub(crate) fn driver(&mut self) -> VirtualDriver {
        VirtualDriver::connect(&mut self.compositor, self.seat)
    }

    /// The place `(dx, dy)` past the point 10 units inside `window`'s corner, on the output.
    pub(crate) fn place(&self, window: WindowId, (dx, dy): (f64, f64)) -> (f64, f64) {
        let (_, x, y) = inside(&self.compositor, window);
        (x + dx, y + dy)
    }

    pub(crate) fn move_to(&mut self, (x, y): (f64, f64)) -> PointerDescription {
        self.compositor
            .pointer_move(self.seat, Some(self.output), x, y)
            .expect("a move")
    }

    pub(crate) fn button(&mut self, button: u32, pressed: bool) -> PointerDescription {
        self.compositor
            .pointer_button(self.seat, button, pressed)
            .expect("a button")
    }

    pub(crate) fn key(&mut self, code: u32, pressed: bool) {
        self.compositor
            .key_code(self.seat, code, pressed)
            .expect("a key");
    }

    /// What `program` was told since it was last read, once Yuna read its requests.
    pub(crate) fn lines(&mut self, program: &mut InputClient) -> Vec<String> {
        program.roundtrip(&mut self.compositor);
        told(program)
    }

    /// Reads what every program was told, and forgets it.
    pub(crate) fn forget(&mut self, programs: &mut [&mut InputClient]) {
        for program in programs {
            self.lines(program);
        }
    }
}

/// What `surface` is to `program`: `window 0`, `popup 0`, `part 0` for a subsurface.
fn name(program: &InputClient, surface: &WlSurface) -> String {
    let state = &program.client.state;
    let windows = state.windows.iter().map(|window| &window.surface);
    let parts = state.subsurfaces.iter().map(|part| &part.surface);
    if let Some(index) = windows.into_iter().position(|own| own == surface) {
        format!("window {index}")
    } else if let Some(index) = parts.into_iter().position(|own| own == surface) {
        format!("part {index}")
    } else if let Some(index) =
        (0..program.client.popup_count()).position(|i| program.client.popup(i).surface == *surface)
    {
        format!("popup {index}")
    } else {
        "a surface gone".to_owned()
    }
}

/// The events `program` read since the last call, a line each.
pub(crate) fn told(program: &mut InputClient) -> Vec<String> {
    let events = program.take_events();
    let of = |surface: &WlSurface| name(program, surface);
    let side = |horizontal: bool| if horizontal { "across" } else { "down" };
    let way = |pressed: bool| if pressed { "press" } else { "release" };
    events
        .iter()
        .map(|event| match event {
            InputEvent::PointerEnter { surface, x, y, .. } => {
                format!("enter {} at {x},{y}", of(surface))
            }
            InputEvent::PointerLeave { surface } => format!("leave {}", of(surface)),
            InputEvent::Motion { x, y } => format!("motion {x},{y}"),
            InputEvent::Button {
                button, pressed, ..
            } => match *button {
                BUTTON_LEFT => format!("{} left", way(*pressed)),
                BUTTON_RIGHT => format!("{} right", way(*pressed)),
                other => format!("{} button {other:#x}", way(*pressed)),
            },
            InputEvent::Axis { horizontal, value } => {
                format!("scroll {} {value}", side(*horizontal))
            }
            InputEvent::Value120 { horizontal, steps } => {
                format!("wheel {} {steps}/120", side(*horizontal))
            }
            InputEvent::Discrete { horizontal, steps } => {
                format!("wheel {} {steps}", side(*horizontal))
            }
            InputEvent::AxisSource(source) => format!("from a {source:?}").to_lowercase(),
            InputEvent::AxisStop { horizontal } => format!("stop {}", side(*horizontal)),
            InputEvent::AxisDirection {
                horizontal,
                identical,
            } => format!(
                "{} {}",
                if *identical { "with" } else { "against" },
                side(*horizontal)
            ),
            InputEvent::Frame => "frame".to_owned(),
            InputEvent::KeyboardEnter { surface, keys, .. } => {
                // The protocol gives them no order.
                let mut keys = keys.clone();
                keys.sort_unstable();
                format!("keyboard on {} holding {keys:?}", of(surface))
            }
            InputEvent::KeyboardLeave { surface } => format!("keyboard off {}", of(surface)),
            InputEvent::Key { key, pressed, .. } => format!("{} key {key}", way(*pressed)),
            InputEvent::Modifiers { depressed } => format!("modifiers {depressed}"),
            InputEvent::Keymap => "keymap".to_owned(),
            InputEvent::DragEnter { surface, .. } => format!("drag over {}", of(surface)),
            InputEvent::DragMotion { .. } => "drag motion".to_owned(),
            InputEvent::DragLeave => "drag off".to_owned(),
            InputEvent::Drop => "drop".to_owned(),
        })
        .collect()
}

/// The serial of the last press of a button `program` read, and forgets its events.
pub(crate) fn press_serial(program: &mut InputClient) -> u32 {
    program
        .take_events()
        .iter()
        .rev()
        .find_map(|event| match event {
            InputEvent::Button {
                pressed: true,
                serial,
                ..
            } => Some(*serial),
            _ => None,
        })
        .expect("a press")
}

/// A menu of 100 × 80 whose corner is `at` in window 0 of `program`, drawn; with `serial`, it
/// takes a grab.
pub(crate) fn menu(
    scene: &mut Scene,
    program: &mut InputClient,
    at: (i32, i32),
    serial: Option<u32>,
) -> usize {
    let placement = Placement::below_right((100, 80), (at.0 - 1, at.1 - 1, 1, 1));
    let popup = program.client.create_popup(Parent::Window(0), placement);
    if let Some(serial) = serial {
        let seat = program.wl_seat(SEAT);
        program.client.grab_popup_on(popup, &seat, serial);
    }
    program.client.commit_popup(popup);
    program.roundtrip(&mut scene.compositor);
    program.client.ack_popup(popup);
    program.client.attach_popup(popup, 100, 80, RED);
    program.client.commit_popup(popup);
    program.roundtrip(&mut scene.compositor);
    popup
}

// The pointer.

/// Over a window, onto a subsurface of it, back and off: each surface left and entered with the
/// place in it, each in a frame of its own.
#[test]
fn each_surface_crossed_is_left_then_entered() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    program.client.add_subsurface_at(0, (50, 0));
    program.client.commit(0);
    scene.lines(&mut program);
    settle(&mut scene.compositor);
    for dx in [0.0, 5.0, 45.0, 0.0] {
        scene.move_to(scene.place(window, (dx, 0.0)));
    }
    scene.move_to(NOWHERE);
    assert_eq!(
        scene.lines(&mut program),
        [
            "enter window 0 at 10,10",
            "frame",
            "motion 15,10",
            "frame",
            "leave window 0",
            "frame",
            "enter part 0 at 5,10",
            "frame",
            "leave part 0",
            "frame",
            "enter window 0 at 10,10",
            "frame",
            "leave window 0",
            "frame",
        ]
    );
}

/// While a button is held, the pointer stays on the window pressed, told places outside it, and
/// the window under it is told nothing; a second button changes nothing, and the last release
/// ends it. The pointer then stays on that window until it moves: a click without a motion
/// reaches the pressed window, not the one under it. The debt gives that end to M2.12e.
#[test]
fn a_button_held_keeps_the_pointer_on_its_window_until_the_next_motion() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    // The press gave its window the keyboard: arranged now, so that nothing is at the release.
    settle(&mut scene.compositor);
    scene.forget(&mut [&mut first, &mut second]);

    scene.button(BUTTON_RIGHT, true);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, false);
    scene.move_to(scene.place(two, (1.0, 0.0)));
    let released = scene.button(BUTTON_RIGHT, false);
    settle(&mut scene.compositor);
    let across = scene.place(two, (0.0, 0.0)).0 - scene.place(one, (0.0, 0.0)).0;
    assert_eq!(
        scene.lines(&mut first),
        [
            "press right".to_owned(),
            "frame".to_owned(),
            format!("motion {},10", across + 10.0),
            "frame".to_owned(),
            "release left".to_owned(),
            "frame".to_owned(),
            format!("motion {},10", across + 11.0),
            "frame".to_owned(),
            "release right".to_owned(),
            "frame".to_owned(),
        ]
    );
    assert_eq!(released.window, Some(one), "not the window under it");
    assert_eq!(scene.lines(&mut second), NOTHING);

    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut first),
        ["press left", "frame", "release left", "frame"]
    );
    assert_eq!(scene.lines(&mut second), NOTHING);

    scene.move_to(scene.place(two, (2.0, 0.0)));
    assert_eq!(scene.lines(&mut first), ["leave window 0", "frame"]);
    assert_eq!(
        scene.lines(&mut second),
        ["enter window 0 at 12,10", "frame"]
    );
}

/// A menu opens under a pointer that does not move: nothing is told, and the menu is entered at
/// the next motion. It goes, its surface destroyed: again nothing, until a motion enters the
/// window, the menu's `leave` never sent, for it names no surface any more. The debt gives the
/// wait for a motion to M2.12e.
#[test]
fn a_menu_under_a_still_pointer_is_entered_at_the_next_motion() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.forget(&mut [&mut program]);
    let popup = menu(&mut scene, &mut program, (5, 5), None);
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), NOTHING);
    scene.move_to(scene.place(window, (1.0, 0.0)));
    assert_eq!(
        scene.lines(&mut program),
        ["leave window 0", "frame", "enter popup 0 at 6,5", "frame"]
    );

    program.client.destroy_popup(popup);
    scene.lines(&mut program);
    settle(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), NOTHING);
    scene.move_to(scene.place(window, (2.0, 0.0)));
    assert_eq!(
        scene.lines(&mut program),
        ["frame", "enter window 0 at 12,10", "frame"]
    );
}

/// A window whose input region leaves the still pointer out keeps it, clicks included, until the
/// next motion. The debt gives it to M2.12e.
#[test]
fn an_input_region_changed_under_a_still_pointer_counts_at_the_next_motion() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    settle(&mut scene.compositor);
    scene.forget(&mut [&mut program]);
    let surface = program.client.window(0).surface.clone();
    program
        .client
        .set_input_region(&surface, &[(200, 0, 100, 300)]);
    program.client.commit(0);
    scene.lines(&mut program);
    settle(&mut scene.compositor);
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut program),
        ["press left", "frame", "release left", "frame"]
    );
    scene.move_to(scene.place(window, (1.0, 0.0)));
    assert_eq!(scene.lines(&mut program), ["leave window 0", "frame"]);
}

/// An output shrunk under the pointer leaves it where it was, on no output, until it moves; a
/// relative motion then brings it back onto the output. The debt gives it to M2.12e.
#[test]
fn a_pointer_on_an_output_that_shrinks_is_on_none_until_it_moves() {
    let mut scene = Scene::new();
    assert_eq!(scene.move_to(NOWHERE).output, Some(scene.output));
    let smaller = OutputMode::new(1280, 720, 60.0, 1.0).expect("a mode");
    scene
        .compositor
        .configure_output(scene.output, smaller)
        .expect("a mode change");
    settle(&mut scene.compositor);
    assert_eq!(scene.compositor.pointer(scene.seat).output, None);

    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    driver.move_by(pointer, -1.0, 0.0);
    driver.roundtrip(&mut scene.compositor);
    let back = scene.compositor.pointer(scene.seat);
    assert_eq!(back.output, Some(scene.output));
    assert!(
        back.x > 1279.0 && back.x < 1280.0 && back.y > 719.0 && back.y < 720.0,
        "the corner nearest: {back:?}"
    );
}

/// A program takes a second pointer and a second keyboard while the first are on its window, a
/// key held, as a second toolkit in one program does: they are told so at once, the keymap first
/// and the key held in the `enter`; each event then reaches both.
#[test]
fn a_pointer_and_a_keyboard_taken_late_are_told_where_they_are() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.key(KEY_A, true);
    scene.forget(&mut [&mut program]);
    program.take_pointer_and_keyboard_again();
    assert_eq!(
        scene.lines(&mut program),
        [
            "enter window 0 at 10,10",
            "frame",
            "keymap",
            "keyboard on window 0 holding [30]",
            "modifiers 0",
        ]
    );
    scene.move_to(scene.place(window, (1.0, 0.0)));
    scene.key(KEY_A, false);
    let lines = scene.lines(&mut program);
    for line in ["motion 11,10", "frame", "release key 30"] {
        assert_eq!(
            lines.iter().filter(|told| *told == line).count(),
            2,
            "{line} for each of the two: {lines:?}"
        );
    }
    assert_eq!(lines.len(), 6, "{lines:?}");
}

/// A program whose `wl_seat` is older than version 8 is told a wheel's whole steps alone: parts
/// of a step scroll, and count towards the next whole one, each way.
#[test]
fn an_older_program_is_told_a_wheels_whole_steps() {
    let mut scene = Scene::new();
    let mut program = InputClient::connect_at(&mut scene.compositor, scene.seat, SEAT, 7);
    let window = scene.window(&mut program);
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.forget(&mut [&mut program]);
    let mut lines = Vec::new();
    for steps in [0.25, 0.25, 0.75, 2.0, -0.25, -1.0] {
        scene
            .compositor
            .pointer_scroll(scene.seat, 0.0, steps)
            .expect("a scroll");
        lines.push(scene.lines(&mut program).join(", "));
    }
    assert_eq!(
        lines,
        [
            "from a wheel, scroll down 3.75, frame",
            "from a wheel, scroll down 3.75, frame",
            "from a wheel, wheel down 1, scroll down 11.25, frame",
            "from a wheel, wheel down 2, scroll down 30, frame",
            "from a wheel, scroll down -3.75, frame",
            "from a wheel, wheel down -1, scroll down -15, frame",
        ]
    );
}

/// A window goes while its button and a key are held: the key goes with the keyboard to the
/// window next focused, told held and then released; the button's release is told to the window
/// pressed, whose surface lives on, and which the pointer leaves at its next motion alone.
#[test]
fn a_window_that_goes_keeps_the_button_held_on_it() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, _) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    scene.key(KEY_A, true);
    settle(&mut scene.compositor);
    scene.forget(&mut [&mut first, &mut second]);
    first.client.close(0);
    scene.lines(&mut first);
    settle(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut second),
        ["keyboard on window 0 holding [30]", "modifiers 0"]
    );
    assert_eq!(scene.compositor.pointer(scene.seat).window, None);

    scene.button(BUTTON_LEFT, false);
    scene.key(KEY_A, false);
    assert_eq!(scene.lines(&mut first), ["release left", "frame"]);
    assert_eq!(scene.lines(&mut second), ["release key 30"]);
    scene.move_to(NOWHERE);
    assert_eq!(scene.lines(&mut first), ["leave window 0", "frame"]);
    assert_eq!(scene.lines(&mut second), NOTHING);
}

/// The cursor is the one asked by the program the pointer is on: another's request changes
/// nothing, with its own old serial or with the serial of the one entered. Off every window it is
/// the default again, and stays so when the pointer comes back, until it is asked anew.
#[test]
fn a_cursor_is_asked_by_the_program_under_the_pointer_alone() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    let cursor = |scene: &Scene| scene.compositor.pointer(scene.seat).cursor;
    scene.move_to(scene.place(one, (0.0, 0.0)));
    first.roundtrip(&mut scene.compositor);
    let old = first.pointer_enter_serial();
    scene.move_to(scene.place(two, (0.0, 0.0)));
    second.roundtrip(&mut scene.compositor);
    let new = second.pointer_enter_serial();
    second.set_cursor_shape(new, Shape::Text);
    second.roundtrip(&mut scene.compositor);
    assert_eq!(cursor(&scene), "text");
    for serial in [old, new] {
        first.set_cursor_shape(serial, Shape::Wait);
        first.roundtrip(&mut scene.compositor);
        assert_eq!(cursor(&scene), "text");
    }
    scene.move_to(NOWHERE);
    assert_eq!(cursor(&scene), "default");
    scene.move_to(scene.place(two, (0.0, 0.0)));
    assert_eq!(cursor(&scene), "default");
}

// The keyboard.

/// Keys held as another window takes the keyboard are not told released to the window left; the
/// window entered is told they are held, their modifiers, then their releases.
#[test]
fn keys_held_follow_the_keyboard_to_another_window() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, _) = scene.program();
    scene.key(KEY_LEFT_CTRL, true);
    scene.key(KEY_A, true);
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.forget(&mut [&mut first, &mut second]);
    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    settle(&mut scene.compositor);
    scene.key(KEY_A, false);
    scene.key(KEY_LEFT_CTRL, false);
    assert_eq!(scene.lines(&mut second), ["keyboard off window 0"]);
    assert_eq!(
        scene.lines(&mut first),
        [
            "press left",
            "frame",
            "release left",
            "frame",
            "keyboard on window 0 holding [29, 30]",
            "modifiers 4",
            "release key 30",
            "release key 29",
            "modifiers 0",
        ]
    );
}

/// A key held on the agent's keyboard and on a virtual one is told pressed once, and released
/// when the last lets it go.
#[test]
fn a_key_held_twice_is_released_by_the_last() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "us");
    driver.roundtrip(&mut scene.compositor);
    scene.key(KEY_A, true);
    driver.key(keyboard, KEY_A, true);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), ["press key 30"]);
    scene.key(KEY_A, false);
    assert_eq!(scene.lines(&mut program), NOTHING);
    driver.key(keyboard, KEY_A, false);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(scene.lines(&mut program), ["release key 30"]);
}

/// `type` sends what no key types through a keymap of its own, whose first key is Escape's: with
/// Escape held, the program is told it is pressed again, then released, though the agent holds it
/// still. The debt gives it to M2.12e; the fuzz target `input` found it.
#[test]
fn a_character_no_key_types_presses_a_held_escape_again() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    scene.key(KEY_ESC, true);
    assert_eq!(scene.lines(&mut program), ["press key 1"]);
    scene.compositor.type_text(scene.seat, "É").expect("typed");
    let told = scene.lines(&mut program);
    let keys: Vec<_> = told.iter().filter(|line| line.contains("key ")).collect();
    assert_eq!(keys, ["press key 1", "release key 1"]);
    // Yuna holds it still.
    scene.key(KEY_ESC, false);
    assert_eq!(scene.lines(&mut program).last().unwrap(), "release key 1");
}

/// A French virtual keyboard and the agent's own, used in turn while the agent holds Ctrl: the
/// program is sent a keymap at each change of keyboard, and Ctrl holds through both. The debt
/// gives the keymaps sent to M2.12e.
#[test]
fn two_keymaps_in_turn_are_each_sent_and_keep_ctrl_held() {
    let mut scene = Scene::new();
    let (mut program, _) = scene.program();
    let mut driver = scene.driver();
    let keyboard = driver.add_keyboard(SEAT, "fr");
    driver.roundtrip(&mut scene.compositor);
    scene.key(KEY_LEFT_CTRL, true);
    assert_eq!(scene.lines(&mut program), ["press key 29", "modifiers 4"]);
    for _ in 0..2 {
        driver.key(keyboard, KEY_Q, true);
        driver.key(keyboard, KEY_Q, false);
        driver.roundtrip(&mut scene.compositor);
        assert_eq!(
            scene.lines(&mut program),
            ["keymap", "modifiers 4", "press key 16", "release key 16"]
        );
        scene.key(KEY_A, true);
        scene.key(KEY_A, false);
        assert_eq!(
            scene.lines(&mut program),
            ["keymap", "modifiers 4", "press key 30", "release key 30"]
        );
    }
    scene.key(KEY_LEFT_CTRL, false);
    assert_eq!(scene.lines(&mut program), ["release key 29", "modifiers 0"]);
}

/// A virtual keyboard's Caps Lock makes the agent's own keys capitals when both have one keymap,
/// and not when the agent's keys bring theirs back. The debt gives the shared state to M2.12e.
#[test]
fn a_virtual_keyboards_caps_lock_reaches_the_agents_keys() {
    for (layout, typed) in [("us", "A"), ("fr", "a")] {
        let mut scene = Scene::new();
        let (mut program, _) = scene.program();
        let mut driver = scene.driver();
        let keyboard = driver.add_keyboard(SEAT, layout);
        driver.modifiers(keyboard, 0, 0, CAPS_LOCK);
        driver.roundtrip(&mut scene.compositor);
        scene.key(KEY_A, true);
        scene.key(KEY_A, false);
        program.roundtrip(&mut scene.compositor);
        assert_eq!(program.state.typed, typed, "beside a keyboard in {layout}");
    }
}

// Virtual devices.

/// A virtual pointer's motion reaches the program without the `frame` that should end it, in a
/// frame of Yuna's own. The debt gives it to M2.12e.
#[test]
fn a_virtual_pointers_motion_does_not_wait_for_its_frame() {
    let mut scene = Scene::new();
    let (mut program, window) = scene.program();
    let mut driver = scene.driver();
    let pointer = driver.add_pointer(None);
    let (x, y) = scene.place(window, (0.0, 0.0));
    driver.move_to_without_frame(pointer, (x as u32, y as u32), EXTENT);
    driver.roundtrip(&mut scene.compositor);
    assert_eq!(
        scene.lines(&mut program),
        ["enter window 0 at 10,10", "frame"]
    );
}

// Menus and drags.

/// A program with a menu that holds a grab, opened by a right press on its window, and another
/// program's window; what they were told is read.
pub(crate) fn grabbing_menu(
    scene: &mut Scene,
) -> (InputClient, WindowId, usize, InputClient, WindowId) {
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_RIGHT, true);
    settle(&mut scene.compositor);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let popup = menu(scene, &mut first, (20, 20), Some(serial));
    assert_eq!(
        scene.lines(&mut first),
        [
            "keyboard off window 0",
            "keyboard on popup 0 holding []",
            "modifiers 0",
        ]
    );
    scene.button(BUTTON_RIGHT, false);
    scene.forget(&mut [&mut first, &mut second]);
    (first, one, popup, second, two)
}

/// While a menu holds a grab, the keys go to it, the pointer enters its program's surfaces and no
/// other's, and a press on another program's window dismisses it: that press reaches the window
/// under it, entered in the same frame, and the keyboard goes back to the menu's window.
#[test]
fn a_menus_grab_keeps_the_pointer_and_the_keys_to_its_program() {
    let mut scene = Scene::new();
    let (mut first, one, popup, mut second, two) = grabbing_menu(&mut scene);
    scene.key(KEY_A, true);
    scene.key(KEY_A, false);
    assert_eq!(scene.lines(&mut first), ["press key 30", "release key 30"]);
    scene.move_to(scene.place(one, (15.0, 15.0)));
    let outside = scene.move_to(scene.place(two, (0.0, 0.0)));
    assert_eq!(outside.window, None);
    assert_eq!(
        scene.lines(&mut first),
        [
            "leave window 0",
            "frame",
            "enter popup 0 at 5,5",
            "frame",
            "leave popup 0",
            "frame",
        ]
    );
    assert_eq!(scene.lines(&mut second), NOTHING);

    scene.button(BUTTON_LEFT, true);
    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut first),
        [
            "keyboard off popup 0",
            "keyboard on window 0 holding []",
            "modifiers 0",
        ]
    );
    assert!(first.client.popup(popup).done);
    assert_eq!(
        scene.lines(&mut second),
        [
            "enter window 0 at 10,10",
            "press left",
            "frame",
            "release left",
            "frame",
        ]
    );
}

/// A drag from an entry of a menu that holds a grab, as from a menu of bookmarks, never starts:
/// the window it is taken to is told nothing, and its source neither. The debt gives it to M2.12e.
#[test]
fn a_drag_out_of_a_menu_with_a_grab_never_starts() {
    let mut scene = Scene::new();
    let (mut first, one, popup, mut second, two) = grabbing_menu(&mut scene);
    scene.move_to(scene.place(one, (15.0, 15.0)));
    scene.button(BUTTON_LEFT, true);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let origin = first.client.popup(popup).surface.clone();
    let source = first.start_drag(&origin, serial);
    scene.lines(&mut first);
    scene.move_to(scene.place(two, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, false);
    assert_eq!(scene.lines(&mut second), NOTHING);
    first.roundtrip(&mut scene.compositor);
    assert_eq!(first.state.sources[source], DragSource::default());
    assert!(!first.client.popup(popup).done, "the menu stays");
}

/// During a drag the pointer leaves its window and enters none; the data device tells where it
/// is, from the first motion on. Keys still go to the window with the keyboard, Escape cancels
/// nothing, and another button is told to no one. A release over a window that accepted nothing
/// cancels the drag, and the pointer enters that window at once.
#[test]
fn a_drag_takes_the_pointer_and_leaves_the_keys() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (mut second, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    scene.forget(&mut [&mut first, &mut second]);
    let origin = first.client.window(0).surface.clone();
    let source = first.start_drag(&origin, serial);
    assert_eq!(scene.lines(&mut first), NOTHING, "nothing until a motion");
    scene.move_to(scene.place(one, (1.0, 0.0)));
    scene.move_to(scene.place(one, (2.0, 0.0)));
    scene.move_to(scene.place(two, (0.0, 0.0)));
    assert_eq!(
        scene.lines(&mut first),
        [
            "leave window 0",
            "frame",
            "drag over window 0",
            "drag motion",
            "drag off",
        ]
    );
    assert_eq!(scene.lines(&mut second), ["drag over window 0"]);

    scene.key(KEY_ESC, true);
    scene.key(KEY_ESC, false);
    scene.button(BUTTON_RIGHT, true);
    scene.button(BUTTON_RIGHT, false);
    assert_eq!(scene.lines(&mut first), ["press key 1", "release key 1"]);
    assert_eq!(scene.lines(&mut second), NOTHING);
    assert_eq!(first.state.sources[source], DragSource::default());

    scene.button(BUTTON_LEFT, false);
    assert_eq!(
        scene.lines(&mut second),
        ["drag off", "enter window 0 at 10,10", "frame"]
    );
    assert_eq!(scene.lines(&mut first), NOTHING);
    assert!(first.state.sources[source].cancelled);
}

/// A drag's icon is drawn nowhere: neither under the pointer nor beside it. The debt gives it to
/// M2.12f.
#[test]
fn a_drags_icon_is_not_drawn() {
    let mut scene = Scene::new();
    let mut program = SelectionClient::connect_to(&mut scene.compositor, scene.seat);
    program.take_pointer(&mut scene.compositor);
    crate::drags::open(&mut scene.compositor, &mut program.client);
    let window = windows_of(&scene.compositor, scene.seat)[0];
    scene.move_to(scene.place(window, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    program.roundtrip(&mut scene.compositor);
    let icon = program.client.bare_surface();
    let origin = program.client.window(0).surface.clone();
    let serial = program.press_serial();
    program.start_drag_with_icon(&origin, &icon, serial);
    program
        .client
        .attach_pixels_to(&icon, 32, 32, &[GREEN; 32 * 32]);
    icon.commit();
    program.roundtrip(&mut scene.compositor);
    let (x, y) = scene.place(window, (30.0, 30.0));
    scene.move_to((x, y));
    settle(&mut scene.compositor);
    program.roundtrip(&mut scene.compositor);
    assert_eq!(program.state.drags.len(), 1, "the drag is over its window");
    for (dx, dy) in [(0, 0), (8, 8), (24, 24)] {
        let place = PixelRect::pixel(x as u32 + dx, y as u32 + dy);
        let pixel = scene
            .compositor
            .read_pixels(scene.output, place)
            .expect("the pixel reads");
        assert_eq!(pixel, [255, 0, 0, 255], "the window's red at +{dx},+{dy}");
    }
}

// A program that reads nothing.

/// Moves the pointer in `window`, 100 motions a round, until `window`'s program, which reads
/// nothing, is cut off: the motions sent, once its window is gone and it is told gone, with no
/// error of its own.
fn motions_until_cut_off(scene: &mut Scene, window: WindowId) -> u32 {
    scene.compositor.watch_events();
    let (x, y) = scene.place(window, (0.0, 0.0));
    let mut motions = 0;
    while scene
        .compositor
        .windows()
        .iter()
        .any(|open| open.id == window)
    {
        assert!(motions < 1_000_000, "it was never cut off");
        for step in 0..100 {
            scene.move_to((x + f64::from(step % 50), y));
        }
        motions += 100;
        scene
            .compositor
            .dispatch(Some(Duration::ZERO))
            .expect("the compositor dispatches");
    }
    let left: Vec<Event> = scene
        .compositor
        .take_events()
        .into_iter()
        .filter(|event| matches!(event, Event::ClientLeft { .. }))
        .collect();
    assert!(
        matches!(left[..], [Event::ClientLeft { error: None, .. }]),
        "told as a program that left: {left:?}"
    );
    println!("cut off after {motions} motions");
    motions
}

/// A frozen program under a pointer that moves is cut off once the 1 MiB kept for it is full of
/// motions, 28 bytes each with its frame, as if it had left. The debt gives it to M2.12e, where
/// motion never ends a program (ADR-0136, ADR-0223).
#[test]
fn motion_cuts_off_a_program_that_reads_nothing() {
    let mut scene = Scene::new();
    let (_frozen, window) = scene.program();
    let motions = motions_until_cut_off(&mut scene, window);
    let held = u32::try_from(CLIENT_BUFFER_BYTES / 28).expect("some 37,000");
    assert!(motions >= held && motions < 4 * held, "{motions}");
}

/// So is one under a drag, whose data device is told each motion, 20 bytes. The debt gives it to
/// M2.12e.
#[test]
fn a_drags_motion_cuts_off_a_program_that_reads_nothing() {
    let mut scene = Scene::new();
    let (mut first, one) = scene.program();
    let (_frozen, two) = scene.program();
    scene.move_to(scene.place(one, (0.0, 0.0)));
    scene.button(BUTTON_LEFT, true);
    settle(&mut scene.compositor);
    first.roundtrip(&mut scene.compositor);
    let serial = press_serial(&mut first);
    let origin = first.client.window(0).surface.clone();
    first.start_drag(&origin, serial);
    first.roundtrip(&mut scene.compositor);
    let motions = motions_until_cut_off(&mut scene, two);
    let held = u32::try_from(CLIENT_BUFFER_BYTES / 20).expect("some 52,000");
    assert!(motions >= held && motions < 4 * held, "{motions}");
}
