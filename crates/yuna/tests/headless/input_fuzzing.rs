//! What the fuzz target `input` runs on the bytes it is given (`fuzz/`): steps of an agent's
//! pointer and keyboard, of a driver's virtual devices and of two programs' windows, menus and
//! drags, on one agent's seat, and what must hold after each. The stories run it on the target's
//! seeds, so that it does not rot between two weekly runs.
//!
//! It drives the seat Yuna has today, Smithay's, through a whole headless compositor on the manual
//! clock. `yuna-seat`, the pure model of Stage 2a's M2.12d, reads the same steps without one, many
//! times faster: the target is pointed at it then, and this whole Yuna stays its slower check.

use std::collections::BTreeSet;
use std::time::Duration;

use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{DispatchError, Proxy};
use yuna::{BUTTON_LEFT, BUTTON_RIGHT, ClockMode, Compositor, Config, KeyboardLayout, OutputMode};
use yuna_types::{OutputId, SeatId};

use crate::client::{Parent, Placement};
use crate::input_client::{InputClient, InputEvent};
use crate::virtual_input_client::VirtualDriver;

const SEAT: &str = "agent-2";
/// A step's bytes: what to do, then two that say to what and how.
const STEP: usize = 3;
/// The steps read of one input: past them, more says nothing that a new input would not.
const MAX_STEPS: usize = 48;
/// The windows a program opens, and the menus open on them, at once.
const MAX_WINDOWS: usize = 3;
const MAX_MENUS: usize = 3;
/// The virtual keyboards, then pointers, a driver makes in one input.
const MAX_DEVICES: usize = 3;
const MENU: (i32, i32) = (120, 200);
/// Linux's codes of the keys pressed: Tab, A, 2, both Shifts, left Ctrl, AltGr, Caps Lock. Neither
/// Escape nor 1, the codes under which `type_text` types the first two characters that no key
/// types, held or not (`docs/debt.md`, paid at M2.12e).
const KEYS: [u32; 8] = [15, 30, 3, 42, 54, 29, 100, 58];
/// The layouts the seat and the virtual keyboards take: their names, then XKB's options.
const LAYOUTS: [(&str, &str); 4] = [
    ("us", ""),
    ("fr", ""),
    ("us,ru", "grp:alt_shift_toggle"),
    ("de", "caps:swapescape"),
];

/// How often the steps took effect where most sequences do nothing: the stories check that the
/// seeds reach it.
#[derive(Debug, Default)]
pub struct Reach {
    /// Menus opened whose grab Yuna took.
    menus_grabbing: u32,
    drops: u32,
}

/// Reads `bytes` as steps, and runs them on a Yuna of their own.
///
/// # Panics
///
/// When Yuna panics, when its windows, its popups or its keyboard contradict themselves after a
/// step, when a program is told what cannot follow what it was told before ([`Told`]), when Yuna
/// ends one, which breaks no protocol here, and when a button or a key stays held at the end.
pub fn run(bytes: &[u8]) -> Reach {
    let mut scene = Scene::new();
    let (steps, _) = bytes.as_chunks::<STEP>();
    for &[what, a, b] in steps.iter().take(MAX_STEPS) {
        scene.step(what, a, b);
        scene.check();
    }
    scene.end()
}

/// One seat, two programs and a driver.
struct Scene {
    compositor: Compositor,
    seat: SeatId,
    output: OutputId,
    programs: [Program; 2],
    driver: VirtualDriver,
    keyboards: usize,
    pointers: usize,
    menus_grabbing: u32,
    /// Whether a menu was open since the last check.
    menu_open: bool,
}

/// A program: a client and what it knows of its own windows.
struct Program {
    input: InputClient,
    told: Told,
    windows: Vec<usize>,
    /// Its menus open, each with its parent, the last on top.
    menus: Vec<usize>,
    /// How many of them, from the window up, asked for a grab.
    grabs: usize,
    /// The last serial it was given by a press, a key or an `enter`.
    serial: u32,
    /// The serial of the last press of a button it was told, which a drag names.
    press_serial: u32,
    /// The serial of the last drag's `enter`.
    drag_serial: Option<u32>,
}

/// What a program was last told of where the devices are: every event must follow from it.
#[derive(Default)]
struct Told {
    /// The surface each is on.
    pointer: Option<WlSurface>,
    keyboard: Option<WlSurface>,
    drag: Option<WlSurface>,
    /// The buttons pressed since the pointer entered its surface, and not released.
    buttons: BTreeSet<u32>,
    keys: BTreeSet<u32>,
    /// The pointer's last event, while no `frame` ended it.
    unframed: Option<InputEvent>,
    /// Whether the keyboard entered with no word yet of its modifiers.
    modifiers_owed: bool,
    /// Whether the drag was dropped: its `leave` alone may follow.
    dropped: bool,
    drops: u32,
}

impl Scene {
    fn new() -> Scene {
        let mut compositor = Compositor::new(Config {
            clock: ClockMode::Manual,
            listen: false,
            ..Config::default()
        })
        .expect("the compositor starts");
        let seat = compositor.add_seat().expect("a seat");
        assert_eq!(seat, SeatId(2));
        let output = compositor
            .add_output(seat, mode(0))
            .expect("the seat's output");
        let programs = [
            Program::connect(&mut compositor, seat),
            Program::connect(&mut compositor, seat),
        ];
        let driver = VirtualDriver::connect(&mut compositor, seat);
        let mut scene = Scene {
            compositor,
            seat,
            output,
            programs,
            driver,
            keyboards: 0,
            pointers: 0,
            menus_grabbing: 0,
            menu_open: false,
        };
        // A window to start from, as most of what the devices do needs one.
        scene.open_window(0);
        scene.settle();
        scene.check();
        scene
    }

    /// One step. What Yuna refuses is no fault: a release of a key not held, a place off the
    /// output.
    fn step(&mut self, what: u8, a: u8, b: u8) {
        let program = usize::from(a & 1);
        let pick = usize::from(b);
        match what % 24 {
            0 | 1 => {
                let (x, y) = (f64::from(a) * 7.5, f64::from(b) * 4.2);
                let _ = self
                    .compositor
                    .pointer_move(self.seat, Some(self.output), x, y);
            }
            2 | 3 => {
                let button = [BUTTON_LEFT, BUTTON_RIGHT][usize::from(b & 1)];
                let _ = self
                    .compositor
                    .pointer_button(self.seat, button, a & 1 == 0);
            }
            4 => {
                let (dx, dy) = (f64::from(a as i8) / 16.0, f64::from(b as i8) / 16.0);
                let _ = self.compositor.pointer_scroll(self.seat, dx, dy);
            }
            5 | 6 => {
                let key = KEYS[pick % KEYS.len()];
                let _ = self.compositor.key_code(self.seat, key, a & 1 == 0);
            }
            7 => {
                let _ = self.compositor.type_text(self.seat, "aÉ");
            }
            8 => {
                let (layout, options) = LAYOUTS[pick % LAYOUTS.len()];
                let layout = KeyboardLayout {
                    layout: layout.to_owned(),
                    variant: String::new(),
                    options: options.to_owned(),
                };
                let _ = self.compositor.set_keyboard_layout(self.seat, layout);
            }
            9 => self.open_window(program),
            10 => self.programs[program].close_window(pick),
            11 => self.programs[program].unmap_window(pick),
            12 | 13 => self.open_menu(program, a & 2 == 0, b),
            14 => self.programs[program].close_menus(pick),
            15 => self.programs[program].start_drag(pick),
            16 => self.programs[program].accept_drag(),
            17 => self.programs[program].change_input_region(pick),
            18 => self.settle(),
            19 => {
                let by = Duration::from_millis(u64::from(b));
                self.compositor.advance(by).expect("the clock moves");
            }
            20 => {
                self.compositor
                    .configure_output(self.output, mode(b))
                    .expect("the output takes the mode");
            }
            21 => self.virtual_pointer(a, b),
            22 => self.virtual_keyboard(a, b),
            _ => self.leave(program),
        }
    }

    /// Lets every client's requests be read and its events come, then checks what each was told
    /// and what Yuna holds. The programs and the driver never break the protocol: Yuna ends none.
    fn check(&mut self) {
        self.driver.roundtrip(&mut self.compositor);
        // Yuna sends what ends a menu's grab without its `frame`, but at a press
        // (`docs/debt.md`, paid at M2.12e).
        let menu_open = self
            .programs
            .iter()
            .any(|program| !program.menus.is_empty());
        let may_owe_a_frame = std::mem::replace(&mut self.menu_open, menu_open) || menu_open;
        let held = self.compositor.pointer(self.seat).buttons;
        for program in &mut self.programs {
            let read = program.read(&mut self.compositor);
            read.expect("Yuna ends no program that broke nothing");
            program.told.check_settled(&held, may_owe_a_frame);
        }
        self.compositor
            .check_windows()
            .expect("the windows hold together");
        self.compositor
            .check_popups_and_keyboard()
            .expect("the popups and the keyboard hold together");
    }

    /// Lets go of everything, and closes the driver and the programs: nothing of theirs may stay
    /// behind.
    fn end(mut self) -> Reach {
        let drops = self.programs.iter().map(|program| program.told.drops).sum();
        for button in [BUTTON_LEFT, BUTTON_RIGHT] {
            let _ = self.compositor.pointer_button(self.seat, button, false);
        }
        for key in KEYS {
            let _ = self.compositor.key_code(self.seat, key, false);
        }
        self.driver = VirtualDriver::connect(&mut self.compositor, self.seat);
        for program in 0..self.programs.len() {
            self.leave(program);
        }
        self.settle();
        self.check();
        let buttons = self.compositor.pointer(self.seat).buttons;
        assert!(buttons.is_empty(), "{buttons:?} stay held");
        // Refused while the seat holds a key.
        self.compositor
            .set_keyboard_layout(self.seat, KeyboardLayout::agents_default())
            .expect("no key stays held");
        assert_eq!(self.compositor.windows().len(), 0, "a window stays");
        assert_eq!(self.compositor.keyboard_window(self.seat), None);
        // Closed, for Smithay never frees the keymap of a seat still open when Yuna goes.
        self.compositor
            .remove_seat(self.seat)
            .expect("the seat closes");
        Reach {
            menus_grabbing: self.menus_grabbing,
            drops,
        }
    }

    /// Runs the deadlines armed: the windows are arranged, and what follows of it.
    fn settle(&mut self) {
        for _ in 0..4 {
            let Some(at) = self.compositor.next_deadline() else {
                return;
            };
            let by = at.saturating_sub(self.compositor.now());
            self.compositor.advance(by).expect("the clock moves");
        }
    }

    /// Ends `program`'s connection as a program that dies does, and starts another.
    fn leave(&mut self, program: usize) {
        // The new one first: the old one's end is then read by the round that follows.
        let new = Program::connect(&mut self.compositor, self.seat);
        self.programs[program] = new;
    }

    fn open_window(&mut self, program: usize) {
        let program = &mut self.programs[program];
        if program.windows.len() == MAX_WINDOWS {
            return;
        }
        let client = &mut program.input.client;
        let window = client.create_window();
        client.commit(window);
        if program.read(&mut self.compositor).is_err() {
            return;
        }
        let client = &mut program.input.client;
        client.ack(window);
        client.attach(window, 400, 300, 0xFF_FF_00_00);
        client.commit(window);
        program.windows.push(window);
    }

    /// Opens a menu on the program's menu on top, or on a window; its grab, when asked, names the
    /// program's last serial, or one that Yuna never gave. Over a menu without a grab it asks for
    /// none: xdg-shell makes that a program's error.
    fn open_menu(&mut self, program: usize, grab: bool, b: u8) {
        let program = &mut self.programs[program];
        let parent = match (program.menus.last(), program.windows.as_slice()) {
            (Some(menu), _) if program.menus.len() < MAX_MENUS => Parent::Popup(*menu),
            (None, windows) if !windows.is_empty() => {
                Parent::Window(windows[usize::from(b) % windows.len()])
            }
            _ => return,
        };
        let grab = grab && program.grabs == program.menus.len();
        program.grabs += usize::from(grab);
        let serial = if b & 0x80 == 0 { program.serial } else { 0 };
        let client = &mut program.input.client;
        let at = i32::from(b & 0x7F);
        let menu = client.create_popup(parent, Placement::below_right(MENU, (at, at, 10, 10)));
        if grab {
            client.grab_popup(menu, serial);
        }
        client.commit_popup(menu);
        program.menus.push(menu);
        // A menu whose grab is refused is dismissed, with or without a first configure.
        if program.read(&mut self.compositor).is_err()
            || program.input.client.popup(menu).configures.is_empty()
        {
            return;
        }
        let client = &mut program.input.client;
        client.ack_popup(menu);
        client.attach_popup(menu, MENU.0, MENU.1, 0xFF_00_00_FF);
        client.commit_popup(menu);
        self.menus_grabbing += u32::from(grab && !client.popup(menu).done);
    }

    /// Makes, moves, presses, turns or destroys one of the driver's virtual pointers.
    fn virtual_pointer(&mut self, a: u8, b: u8) {
        if self.pointers == 0 || (a & 7 == 0 && self.pointers < MAX_DEVICES) {
            self.driver.add_pointer(Some(SEAT));
            self.pointers += 1;
            return;
        }
        let pointer = usize::from(a >> 3) % self.pointers;
        let driver = &self.driver;
        match a & 7 {
            0 | 1 => driver.move_to(pointer, (u32::from(b), u32::from(b)), (256, 256)),
            2 => driver.move_to_without_frame(pointer, (u32::from(b), 40), (256, 256)),
            3 => driver.move_by(pointer, f64::from(b as i8), f64::from(b as i8)),
            4 | 5 => driver.button(pointer, BUTTON_LEFT, b & 1 == 0),
            6 => driver.wheel(pointer, i32::from(b as i8) / 32),
            _ => driver.destroy_pointer(pointer),
        }
    }

    /// Makes, gives a keymap to, presses or destroys one of the driver's virtual keyboards.
    fn virtual_keyboard(&mut self, a: u8, b: u8) {
        let (layout, _) = LAYOUTS[usize::from(b) % 2];
        if self.keyboards == 0 || (a & 7 == 0 && self.keyboards < MAX_DEVICES) {
            if b & 0x80 == 0 {
                self.driver.add_keyboard(SEAT, layout);
            } else {
                self.driver.add_keyboard_without_keymap(SEAT);
            }
            self.keyboards += 1;
            return;
        }
        let keyboard = usize::from(a >> 3) % self.keyboards;
        let driver = &self.driver;
        match a & 7 {
            0 => driver.change_keymap(keyboard, layout),
            1..=3 => driver.key(keyboard, KEYS[usize::from(b >> 1) % KEYS.len()], b & 1 == 0),
            4 | 5 => driver.modifiers(keyboard, u32::from(b & 0xF), 0, u32::from(b >> 4)),
            6 => {}
            _ => driver.destroy_keyboard(keyboard),
        }
    }
}

impl Program {
    fn connect(compositor: &mut Compositor, seat: SeatId) -> Program {
        Program {
            input: InputClient::connect(compositor, seat, SEAT),
            told: Told::default(),
            windows: Vec::new(),
            menus: Vec::new(),
            grabs: 0,
            serial: 0,
            press_serial: 0,
            drag_serial: None,
        }
    }

    /// A roundtrip, then what the program was told; an error once Yuna ended its connection.
    fn read(&mut self, compositor: &mut Compositor) -> Result<(), DispatchError> {
        let ended = self.input.try_roundtrip(compositor);
        for event in self.input.take_events() {
            match event {
                InputEvent::Button {
                    pressed: true,
                    serial,
                    ..
                } => (self.serial, self.press_serial) = (serial, serial),
                InputEvent::Key { serial, .. } | InputEvent::KeyboardEnter { serial, .. } => {
                    self.serial = serial;
                }
                InputEvent::DragEnter { serial, .. } => self.drag_serial = Some(serial),
                InputEvent::DragLeave => self.drag_serial = None,
                _ => {}
            }
            self.told.follow(&event);
        }
        ended
    }

    fn close_window(&mut self, pick: usize) {
        if self.windows.is_empty() {
            return;
        }
        // xdg-shell has a window's menus closed before it.
        self.close_menus(0);
        let window = self.windows.remove(pick % self.windows.len());
        self.input.client.close(window);
    }

    fn unmap_window(&mut self, pick: usize) {
        if self.windows.is_empty() {
            return;
        }
        self.close_menus(0);
        let window = self.windows.remove(pick % self.windows.len());
        self.input.client.unmap(window);
    }

    /// Closes the menus from the one on top down to `pick`.
    fn close_menus(&mut self, pick: usize) {
        let kept = pick % self.menus.len().max(1);
        self.grabs = self.grabs.min(kept);
        for menu in self.menus.drain(kept..).rev() {
            self.input.client.destroy_popup(menu);
        }
    }

    fn start_drag(&mut self, pick: usize) {
        if !self.windows.is_empty() {
            let window = self.windows[pick % self.windows.len()];
            let origin = self.input.client.window(window).surface.clone();
            self.input.start_drag(&origin, self.press_serial);
        }
    }

    fn accept_drag(&mut self) {
        if let Some(serial) = self.drag_serial {
            self.input.accept_drag(serial);
        }
    }

    /// Leaves a window's input to its left side, as wide as `pick` says.
    fn change_input_region(&mut self, pick: usize) {
        if !self.windows.is_empty() {
            let window = self.windows[pick % self.windows.len()];
            let surface = self.input.client.window(window).surface.clone();
            let width = i32::try_from(pick).expect("a byte");
            self.input
                .client
                .set_input_region(&surface, &[(0, 0, width, 300)]);
            self.input.client.commit(window);
        }
    }
}

impl Told {
    /// Checks that `event` may follow what was told, and notes it.
    fn follow(&mut self, event: &InputEvent) {
        match event {
            InputEvent::PointerEnter { surface, .. } => {
                enters(&mut self.pointer, surface, "the pointer");
                self.buttons.clear();
                self.unframed = Some(event.clone());
            }
            InputEvent::PointerLeave { surface } => {
                leaves(&mut self.pointer, surface, "the pointer");
                self.buttons.clear();
                self.unframed = Some(event.clone());
            }
            InputEvent::Motion { .. }
            | InputEvent::Button { .. }
            | InputEvent::Axis { .. }
            | InputEvent::Value120 { .. }
            | InputEvent::Discrete { .. }
            | InputEvent::AxisSource(_)
            | InputEvent::AxisStop { .. }
            | InputEvent::AxisDirection { .. } => {
                assert!(self.pointer.is_some(), "{event:?} without the pointer");
                self.unframed = Some(event.clone());
                match event {
                    InputEvent::Button {
                        button,
                        pressed: true,
                        ..
                    } => {
                        assert!(self.buttons.insert(*button), "{event:?} of a button held");
                    }
                    // It may come without its press: a menu that a press opened is released on.
                    InputEvent::Button { button, .. } => {
                        self.buttons.remove(button);
                    }
                    _ => {}
                }
            }
            InputEvent::Frame => self.unframed = None,
            InputEvent::KeyboardEnter { surface, keys, .. } => {
                enters(&mut self.keyboard, surface, "the keyboard");
                self.keys = keys.iter().copied().collect();
                self.modifiers_owed = true;
            }
            InputEvent::KeyboardLeave { surface } => {
                leaves(&mut self.keyboard, surface, "the keyboard");
                self.keys.clear();
                self.modifiers_owed = false;
            }
            InputEvent::Key { key, pressed, .. } => {
                assert!(self.keyboard.is_some(), "{event:?} without the keyboard");
                let changed = if *pressed {
                    self.keys.insert(*key)
                } else {
                    self.keys.remove(key)
                };
                assert!(changed, "{event:?} says what the program knew");
            }
            InputEvent::Modifiers { .. } => self.modifiers_owed = false,
            InputEvent::Keymap => {}
            InputEvent::DragEnter { surface, .. } => {
                enters(&mut self.drag, surface, "a drag");
                self.dropped = false;
            }
            InputEvent::DragMotion { .. } | InputEvent::Drop => {
                assert!(self.drag.is_some(), "{event:?} with no drag on the program");
                assert!(!self.dropped, "{event:?} after a drop");
                self.dropped = *event == InputEvent::Drop;
                self.drops += u32::from(self.dropped);
            }
            InputEvent::DragLeave => {
                assert!(self.drag.take().is_some(), "a drag leaves where it was not");
            }
        }
    }

    /// Checks, once all that was sent has come, that nothing is owed: an event's `frame`, unless
    /// `may_owe_a_frame`, an `enter`'s modifiers, the release of a button that the seat no longer
    /// holds, `held` being those it does.
    fn check_settled(&mut self, held: &[u32], may_owe_a_frame: bool) {
        let unframed = self.unframed.take();
        assert!(
            unframed.is_none() || may_owe_a_frame,
            "{unframed:?} has no `frame`"
        );
        assert!(
            !self.modifiers_owed,
            "the keyboard's `enter` has no modifiers"
        );
        if is_on(&self.pointer) {
            let held_by_seat = |button: &u32| held.contains(button);
            assert!(
                self.buttons.iter().all(held_by_seat),
                "of the buttons {:?}, only {held:?} are held: a release was not told",
                self.buttons
            );
        }
    }
}

/// Whether a device is still on the surface it entered: one that its program destroyed is left
/// with no word.
fn is_on(surface: &Option<WlSurface>) -> bool {
    surface.as_ref().is_some_and(Proxy::is_alive)
}

fn enters(on: &mut Option<WlSurface>, surface: &WlSurface, device: &str) {
    assert!(
        !is_on(on),
        "{device} enters a surface before it left another"
    );
    *on = Some(surface.clone());
}

fn leaves(on: &mut Option<WlSurface>, surface: &WlSurface, device: &str) {
    assert_eq!(
        on.take().as_ref(),
        Some(surface),
        "{device} leaves where it was not"
    );
}

/// The output's modes: of three sizes and two scales.
fn mode(pick: u8) -> OutputMode {
    let (width, height) = [(1920, 1080), (1280, 720), (800, 600)][usize::from(pick % 3)];
    let scale = [1.0, 1.5][usize::from(pick >> 7)];
    OutputMode::new(width, height, 60.0, scale).expect("a mode")
}

/// Runs each seed as the weekly fuzzing does: what once broke it is among them.
#[test]
fn the_input_targets_seeds_break_nothing() {
    let seeds = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/input");
    let files: Vec<_> = std::fs::read_dir(seeds)
        .expect("the target's seeds")
        .map(|entry| entry.expect("a seed").path())
        .collect();
    assert!(!files.is_empty(), "the target has no seed");
    let mut reached = Reach::default();
    for file in files {
        println!("{}", file.display());
        let reach = run(&std::fs::read(file).expect("a seed's bytes"));
        reached.menus_grabbing += reach.menus_grabbing;
        reached.drops += reach.drops;
    }
    assert!(
        reached.menus_grabbing > 0 && reached.drops > 0,
        "{reached:?}"
    );
}
