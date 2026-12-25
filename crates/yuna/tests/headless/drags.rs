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
