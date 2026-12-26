//! Drags from one Wayland program to another on an agent's seat: what the source and the target
//! are told, and how a drag ends when a target leaves, is old, or cannot take it. The drags
//! between X11 and Wayland are in `x11_drags.rs`.

use wayland_client::protocol::wl_data_device_manager::DndAction;
use yuna::{BUTTON_LEFT, Compositor};
use yuna_types::{SeatId, WindowId};

use crate::RED;
use crate::client::Client;
use crate::seats::{inside, settle, two_seats, windows_of};
use crate::selection_client::{DragEvent, SelectionClient, SourceDragEvent};

const TEXT: &str = "text/plain;charset=utf-8";

/// A Wayland program's drag of [`TEXT`], for a copy, in the hand on the source's own window, and
/// the window it goes to.
struct Drag {
    compositor: Compositor,
    seat: SeatId,
    source: SelectionClient,
    /// The index of the drag's source among its client's.
    dragged: usize,
    onto: WindowId,
}

/// Opens a drawn window of `client`, half an output wide at most, so that two show at once.
pub fn open(compositor: &mut Compositor, client: &mut Client) {
    let window = client.open_window(compositor);
    client.ack(window);
    client.attach(window, 640, 480, RED);
    client.commit(window);
    client.roundtrip(compositor);
    settle(compositor);
}

impl Drag {
    /// Starts a drag on a seat, once `target`, connected to it, opened its window there.
    fn start(target: impl FnOnce(&mut Compositor, SeatId)) -> Drag {
        let (mut compositor, seat, _) = two_seats();
        let mut source = SelectionClient::connect_to(&mut compositor, seat);
        source.take_pointer(&mut compositor);
        open(&mut compositor, &mut source.client);
        target(&mut compositor, seat);
        let windows = windows_of(&compositor, seat);
        let mut drag = Drag {
            compositor,
            seat,
            source,
            dragged: 0,
            onto: windows[1],
        };
        drag.move_to(windows[0]);
        drag.button(true);
        drag.source.roundtrip(&mut drag.compositor);
        let origin = drag.source.client.window(0).surface.clone();
        let serial = drag.source.press_serial();
        drag.dragged = drag
            .source
            .start_drag_for(&[TEXT], Some(DndAction::Copy), &origin, serial);
        drag.source.roundtrip(&mut drag.compositor);
        drag
    }

    /// [`Drag::start`], onto a window of a program with a data device at `version`.
    fn start_onto(version: u32) -> (Drag, SelectionClient) {
        let mut target = None;
        let drag = Drag::start(|compositor, seat| {
            let mut client = SelectionClient::connect_at(compositor, seat, version);
            open(compositor, &mut client.client);
            target = Some(client);
        });
        (drag, target.expect("the target"))
    }

    fn move_to(&mut self, window: WindowId) {
        let (output, x, y) = inside(&self.compositor, window);
        self.compositor
            .pointer_move(self.seat, Some(output), x, y)
            .expect("a move");
    }

    fn button(&mut self, pressed: bool) {
        self.compositor
            .pointer_button(self.seat, BUTTON_LEFT, pressed)
            .expect("a button");
    }

    /// Moves the drag onto `target`'s window: the `enter`'s serial and offer.
    fn enter(&mut self, target: &mut SelectionClient) -> (u32, usize) {
        self.move_to(self.onto);
        target.roundtrip(&mut self.compositor);
        match target.state.drags.last() {
            Some(&DragEvent::Enter {
                serial,
                offer: Some(offer),
            }) => (serial, offer),
            other => panic!("the drag enters the target: {other:?}"),
        }
    }

    /// Moves the drag onto `target`'s window, which accepts it, and drops it there; its offer.
    fn drop_on(&mut self, target: &mut SelectionClient) -> usize {
        let (serial, offer) = self.enter(target);
        target.accept(offer, serial, Some(TEXT));
        target.roundtrip(&mut self.compositor);
        self.button(false);
        target.roundtrip(&mut self.compositor);
        assert!(target.state.drags.contains(&DragEvent::Drop));
        offer
    }

    /// What the source was told so far, in order.
    fn told(&mut self) -> &[SourceDragEvent] {
        self.source.roundtrip(&mut self.compositor);
        &self.source.source(self.dragged).drag
    }
}

/// The source is told each type its target accepts, and that it accepts none, beside the action
/// chosen: what its program shows under the pointer. Dropped, read and finished, it is told so.
#[test]
fn the_source_of_a_drag_is_told_what_its_target_accepts() {
    use SourceDragEvent::{Action, DropPerformed, Finished, Target};
    let (mut drag, mut target) = Drag::start_onto(3);
    let (serial, offer) = drag.enter(&mut target);
    target.accept(offer, serial, None);
    target.set_actions(offer, DndAction::Copy, DndAction::Copy);
    target.accept(offer, serial, Some(TEXT));
    target.roundtrip(&mut drag.compositor);
    let copy = DndAction::Copy.bits();
    let answered = [Target(None), Action(copy), Target(Some(TEXT.to_owned()))];
    assert_eq!(drag.told(), answered);

    drag.button(false);
    target.roundtrip(&mut drag.compositor);
    let pipe = target.receive(offer, TEXT);
    target.roundtrip(&mut drag.compositor);
    drag.told();
    drag.source.answer(drag.dragged, b"Yuna");
    assert_eq!(pipe.read_all(), b"Yuna");
    target.finish(offer);
    target.roundtrip(&mut drag.compositor);
    assert_eq!(drag.told()[3..], [DropPerformed, Finished]);
}

/// A target that finishes before the drop is left: the source, told so, could delete what it
/// moves while the drag is still in the hand. The drop and its finish then count.
#[test]
fn a_finish_before_the_drop_does_not_count() {
    use SourceDragEvent::{DropPerformed, Finished};
    let (mut drag, mut target) = Drag::start_onto(3);
    let (serial, offer) = drag.enter(&mut target);
    target.set_actions(offer, DndAction::Copy, DndAction::Copy);
    target.accept(offer, serial, Some(TEXT));
    target.finish(offer);
    target.roundtrip(&mut drag.compositor);
    assert!(!drag.told().contains(&Finished));

    drag.button(false);
    target.finish(offer);
    target.roundtrip(&mut drag.compositor);
    assert_eq!(drag.told()[2..], [DropPerformed, Finished]);
}

/// A target whose program leaves after the drop, before it finished, cancels the drag: its
/// source waits for no one.
#[test]
fn a_target_that_leaves_after_the_drop_cancels_the_drag() {
    use SourceDragEvent::{Cancelled, DropPerformed};
    let (mut drag, mut target) = Drag::start_onto(3);
    let (serial, offer) = drag.enter(&mut target);
    target.set_actions(offer, DndAction::Copy, DndAction::Copy);
    target.accept(offer, serial, Some(TEXT));
    target.roundtrip(&mut drag.compositor);
    drag.button(false);
    target.roundtrip(&mut drag.compositor);
    drop(target);
    settle(&mut drag.compositor);
    assert_eq!(drag.told()[2..], [DropPerformed, Cancelled]);
}

/// A target older than `finish`, version 2, is done with the drop once it destroys its offer:
/// the source is told the drag finished, not cancelled.
#[test]
fn a_target_older_than_finish_completes_the_drag_as_it_destroys_its_offer() {
    use SourceDragEvent::{DropPerformed, Finished, Target};
    let (mut drag, mut target) = Drag::start_onto(2);
    let offer = drag.drop_on(&mut target);
    target.destroy_offer(offer);
    target.roundtrip(&mut drag.compositor);
    let told = [Target(Some(TEXT.to_owned())), DropPerformed, Finished];
    assert_eq!(drag.told(), told);
}

/// A drag dropped on a program that takes no drags, without a data device, is cancelled.
#[test]
fn a_drop_on_a_program_without_a_data_device_is_cancelled() {
    let mut target = None;
    let mut drag = Drag::start(|compositor, seat| {
        let mut client = Client::connect_to(compositor, seat);
        open(compositor, &mut client);
        target = Some(client);
    });
    drag.move_to(drag.onto);
    drag.button(false);
    assert_eq!(drag.told(), [SourceDragEvent::Cancelled]);
}

/// Two programs of a seat, each with its window, the pointer pressed on the first's.
struct Pressed {
    compositor: Compositor,
    seat: SeatId,
    windows: Vec<WindowId>,
    pressed: SelectionClient,
    other: SelectionClient,
}

impl Pressed {
    /// The first program's data device at `version`.
    fn at(version: u32) -> Pressed {
        let (mut compositor, seat, _) = two_seats();
        let mut pressed = SelectionClient::connect_at(&mut compositor, seat, version);
        pressed.take_pointer(&mut compositor);
        open(&mut compositor, &mut pressed.client);
        let mut other = SelectionClient::connect_to(&mut compositor, seat);
        open(&mut compositor, &mut other.client);
        let mut scene = Pressed {
            windows: windows_of(&compositor, seat),
            compositor,
            seat,
            pressed,
            other,
        };
        scene.move_to(0, 0.0);
        scene.button(true);
        scene.roundtrip();
        scene
    }

    /// Moves the pointer `dx` into window `at`.
    fn move_to(&mut self, at: usize, dx: f64) {
        let (output, x, y) = inside(&self.compositor, self.windows[at]);
        self.compositor
            .pointer_move(self.seat, Some(output), x + dx, y)
            .expect("a move");
    }

    fn button(&mut self, pressed: bool) {
        self.compositor
            .pointer_button(self.seat, BUTTON_LEFT, pressed)
            .expect("a button");
    }

    fn roundtrip(&mut self) {
        self.pressed.roundtrip(&mut self.compositor);
        self.other.roundtrip(&mut self.compositor);
    }
}

/// A program names the press another was sent: it starts no drag, and nothing of its own is
/// dropped where the user clicks.
#[test]
fn a_program_does_not_drag_with_the_button_another_was_sent() {
    let mut scene = Pressed::at(3);
    let origin = scene.other.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    let dragged = scene
        .other
        .start_drag_for(&[TEXT], Some(DndAction::Copy), &origin, press);
    scene.roundtrip();
    scene.move_to(0, 5.0);
    scene.button(false);
    scene.roundtrip();
    let told = &scene.pressed.state.drags;
    assert!(told.is_empty(), "{told:?}");
    let source = &scene.other.source(dragged).drag;
    assert!(!source.contains(&SourceDragEvent::DropPerformed));
}

/// While a program holds a button, a drag that names another serial than its press's is refused;
/// the press's own then starts one.
#[test]
fn a_drag_starts_with_the_serial_of_its_press_alone() {
    let mut scene = Pressed::at(3);
    let origin = scene.pressed.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    let copy = Some(DndAction::Copy);
    for serial in [0, press.wrapping_sub(1), press.wrapping_add(1)] {
        scene.pressed.start_drag_for(&[TEXT], copy, &origin, serial);
    }
    scene.roundtrip();
    scene.move_to(0, 5.0);
    scene.roundtrip();
    let told = &scene.pressed.state.drags;
    assert!(told.is_empty(), "{told:?}");
    scene.pressed.start_drag_for(&[TEXT], copy, &origin, press);
    scene.roundtrip();
    scene.move_to(0, 7.0);
    scene.roundtrip();
    assert!(!scene.pressed.state.drags.is_empty());
}

/// A drag without a source is told to its own program alone, wherever it goes.
#[test]
fn a_drag_within_a_program_is_told_to_no_other() {
    let mut scene = Pressed::at(3);
    let origin = scene.pressed.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    scene.pressed.start_local_drag(&origin, press);
    scene.roundtrip();
    for (at, dx) in [(0, 5.0), (1, 0.0), (1, 5.0), (0, 0.0), (1, 9.0)] {
        scene.move_to(at, dx);
    }
    scene.button(false);
    scene.roundtrip();
    let told = &scene.other.state.drags;
    assert!(told.is_empty(), "{told:?}");
    let own = &scene.pressed.state.drags;
    assert!(
        own.iter()
            .any(|event| matches!(event, DragEvent::Enter { offer: None, .. })),
        "{own:?}"
    );
}

/// A drag whose source offers no type is told to no program, and cancelled at the release.
#[test]
fn a_drag_that_offers_nothing_enters_no_program() {
    let mut scene = Pressed::at(3);
    let origin = scene.pressed.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    let copy = Some(DndAction::Copy);
    let dragged = scene.pressed.start_drag_for(&[], copy, &origin, press);
    scene.roundtrip();
    for (at, dx) in [(0, 5.0), (1, 0.0), (1, 5.0)] {
        scene.move_to(at, dx);
    }
    scene.button(false);
    scene.roundtrip();
    assert_eq!(scene.pressed.state.drags, []);
    assert_eq!(scene.other.state.drags, []);
    let source = &scene.pressed.source(dragged).drag;
    assert_eq!(*source, [SourceDragEvent::Cancelled]);
}

/// A drag's icon that has another role, a window's surface, is a protocol error.
#[test]
fn a_drags_icon_has_no_other_role() {
    let mut scene = Pressed::at(3);
    let origin = scene.pressed.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    scene.pressed.start_drag_with_icon(&origin, &origin, press);
    let error = scene.pressed.client.protocol_error(&mut scene.compositor);
    assert_eq!(
        (error.interface.as_str(), error.code),
        ("wl_data_device", 0)
    );
}

/// A program older than drags' actions drags to a newer one: the drag is a copy, all the older
/// protocol knew.
#[test]
fn a_drag_from_an_older_program_is_a_copy() {
    let mut scene = Pressed::at(2);
    let origin = scene.pressed.client.window(0).surface.clone();
    let press = scene.pressed.press_serial();
    scene.pressed.start_drag_for(&[TEXT], None, &origin, press);
    scene.roundtrip();
    scene.move_to(1, 0.0);
    scene.roundtrip();
    let Some(&DragEvent::Enter {
        serial,
        offer: Some(offer),
    }) = scene.other.state.drags.last()
    else {
        panic!("{:?}", scene.other.state.drags);
    };
    let both = DndAction::Copy | DndAction::Move;
    scene.other.set_actions(offer, both, DndAction::Move);
    scene.other.accept(offer, serial, Some(TEXT));
    scene.roundtrip();
    let copy = Some(DndAction::Copy.bits());
    assert_eq!(scene.other.state.offers[offer].action, copy);
    scene.button(false);
    scene.roundtrip();
    assert!(scene.other.state.drags.contains(&DragEvent::Drop));
}

/// The ways a target leaves a drag before its drop: it destroys its offer, or its program dies in
/// the round of the release, or before.
#[derive(Debug, Clone, Copy)]
enum Leaves {
    OfferDestroyed,
    Dead,
    LongDead,
}

/// A drag released where its target accepted it, then left, is cancelled: its source waits for no
/// end that never comes.
#[test]
fn a_target_that_left_before_the_drop_takes_none() {
    for leaves in [Leaves::OfferDestroyed, Leaves::Dead, Leaves::LongDead] {
        let (mut drag, mut target) = Drag::start_onto(3);
        let (serial, offer) = drag.enter(&mut target);
        target.set_actions(offer, DndAction::Copy, DndAction::Copy);
        target.accept(offer, serial, Some(TEXT));
        target.roundtrip(&mut drag.compositor);
        let ends = [SourceDragEvent::Finished, SourceDragEvent::Cancelled];
        match leaves {
            Leaves::OfferDestroyed => {
                target.destroy_offer(offer);
                target.roundtrip(&mut drag.compositor);
                // The drag is still in the hand.
                assert!(!drag.told().iter().any(|told| ends.contains(told)));
            }
            Leaves::Dead => drop(target),
            Leaves::LongDead => {
                drop(target);
                settle(&mut drag.compositor);
            }
        }
        drag.button(false);
        settle(&mut drag.compositor);
        let told = drag.told();
        assert_eq!(told.last(), Some(&ends[1]), "{leaves:?}: {told:?}");
    }
}

/// A target too slow, which accepts a drag that left its window meanwhile, is not heard: the
/// source would show that it may be dropped where it may not.
#[test]
fn a_target_that_accepts_once_the_drag_left_is_not_heard() {
    let (mut drag, mut target) = Drag::start_onto(3);
    let (serial, offer) = drag.enter(&mut target);
    let output = inside(&drag.compositor, drag.onto).0;
    drag.compositor
        .pointer_move(drag.seat, Some(output), 1900.0, 1070.0)
        .expect("a move off every window");
    let left = [SourceDragEvent::Action(DndAction::empty().bits())];
    assert_eq!(drag.told(), left);
    target.accept(offer, serial, Some(TEXT));
    target.set_actions(offer, DndAction::Copy, DndAction::Copy);
    target.roundtrip(&mut drag.compositor);
    assert_eq!(drag.told(), left, "once the target answered");
    drag.button(false);
    assert_eq!(drag.told().last(), Some(&SourceDragEvent::Cancelled));
}

/// The ways a source leaves its drag while it is in the hand, over a target that accepted it: its
/// program destroys it, the only way it has to give a drag up; the surface it started on goes; its
/// program dies.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SourceLeaves {
    Destroyed,
    SurfaceGone,
    Dead,
}

/// A drag whose surface or program goes is over at the pointer's next motion: its target is told
/// it leaves, no drop follows the release, and a source still there is cancelled. A drag whose
/// source is destroyed goes on, dropped at the release with nothing left to read: it should end
/// there and then, as over an X11 window (`x11_drags.rs`). M2.12e.
#[test]
fn a_drag_ends_when_its_source_goes() {
    for leaves in [
        SourceLeaves::Destroyed,
        SourceLeaves::SurfaceGone,
        SourceLeaves::Dead,
    ] {
        let (mut drag, mut target) = Drag::start_onto(3);
        let (serial, offer) = drag.enter(&mut target);
        target.set_actions(offer, DndAction::Copy, DndAction::Copy);
        target.accept(offer, serial, Some(TEXT));
        target.roundtrip(&mut drag.compositor);
        target.state.drags.clear();
        match leaves {
            SourceLeaves::Destroyed => drag.source.destroy_source(drag.dragged),
            SourceLeaves::SurfaceGone => {
                drag.source.client.close(0);
                drag.source.client.destroy_surface(0);
            }
            SourceLeaves::Dead => {
                let bystander = SelectionClient::connect_to(&mut drag.compositor, drag.seat);
                drop(std::mem::replace(&mut drag.source, bystander));
            }
        }
        drag.source.roundtrip(&mut drag.compositor);
        settle(&mut drag.compositor);
        target.roundtrip(&mut drag.compositor);
        assert_eq!(target.state.drags, [], "{leaves:?}, before a motion");

        let windows = windows_of(&drag.compositor, drag.seat);
        drag.move_to(*windows.last().expect("the target's window"));
        drag.button(false);
        settle(&mut drag.compositor);
        target.roundtrip(&mut drag.compositor);
        let told = if leaves == SourceLeaves::Destroyed {
            vec![DragEvent::Motion, DragEvent::Drop, DragEvent::Leave]
        } else {
            vec![DragEvent::Leave]
        };
        assert_eq!(target.state.drags, told, "{leaves:?}");
        if leaves == SourceLeaves::SurfaceGone {
            assert_eq!(drag.told().last(), Some(&SourceDragEvent::Cancelled));
        }
    }
}

/// From version 3, a target that accepts no type, or takes no action, is not dropped on, and the
/// source is told so.
#[test]
fn a_target_that_accepts_no_type_or_no_action_is_not_dropped_on() {
    for accepts_type in [false, true] {
        let (mut drag, mut target) = Drag::start_onto(3);
        let (serial, offer) = drag.enter(&mut target);
        if accepts_type {
            target.accept(offer, serial, Some(TEXT));
        } else {
            target.set_actions(offer, DndAction::Copy, DndAction::Copy);
        }
        target.roundtrip(&mut drag.compositor);
        drag.button(false);
        target.roundtrip(&mut drag.compositor);
        assert!(!target.state.drags.contains(&DragEvent::Drop));
        assert_eq!(drag.told().last(), Some(&SourceDragEvent::Cancelled));
    }
}

/// What the protocol forbids a target: to finish once it accepts nothing, to finish twice, to ask
/// anything of an offer finished, and to prefer two actions. Each ends the target alone, and the
/// source is told the drag's end.
#[test]
fn a_target_that_breaks_the_protocol_leaves_alone() {
    const INVALID_FINISH: u32 = 0;
    const INVALID_ACTION: u32 = 2;
    type Breaks = fn(&mut SelectionClient, usize, u32);
    let cases: [(Breaks, u32, SourceDragEvent); 4] = [
        (
            |target, offer, serial| {
                target.accept(offer, serial, None);
                target.finish(offer);
            },
            INVALID_FINISH,
            SourceDragEvent::Cancelled,
        ),
        (
            |target, offer, _| {
                target.finish(offer);
                target.finish(offer);
            },
            INVALID_FINISH,
            SourceDragEvent::Finished,
        ),
        (
            |target, offer, serial| {
                target.finish(offer);
                target.accept(offer, serial, Some(TEXT));
            },
            INVALID_FINISH,
            SourceDragEvent::Finished,
        ),
        (
            |target, offer, _| {
                let both = DndAction::Copy | DndAction::Move;
                target.set_actions(offer, both, both);
            },
            INVALID_ACTION,
            SourceDragEvent::Cancelled,
        ),
    ];
    for (breaks, code, end) in cases {
        let (mut drag, mut target) = Drag::start_onto(3);
        let (serial, offer) = drag.enter(&mut target);
        target.set_actions(offer, DndAction::Copy, DndAction::Copy);
        target.accept(offer, serial, Some(TEXT));
        target.roundtrip(&mut drag.compositor);
        drag.button(false);
        target.roundtrip(&mut drag.compositor);
        breaks(&mut target, offer, serial);
        let error = target.client.protocol_error(&mut drag.compositor);
        assert_eq!(
            (error.interface.as_str(), error.code),
            ("wl_data_offer", code)
        );
        settle(&mut drag.compositor);
        assert_eq!(drag.told().last(), Some(&end));
    }
}
