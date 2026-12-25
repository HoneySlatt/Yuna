//! A client's late drawing (ADR-0211): a commit whose buffer a GPU has not drawn waits whole, what
//! its surface showed stays shown, and no frame of Yuna's waits for it. Then what must not wait, or
//! not be lost, because a commit does.
//!
//! No GPU here: the test says which buffers are not drawn yet, and when each is.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::Duration;

use proptest::prelude::*;
use rustix::event::{EventfdFlags, eventfd};
use wayland_client::Proxy;
use wayland_client::protocol::wl_surface::WlSurface;
use yuna::rest::Source;
use yuna::{Compositor, HeldFrames, OWNER_SEAT, PageLimits};
use yuna_types::WindowId;

use crate::client::{Client, Parent, Placement};
use crate::popups::pixel;
use crate::{
    BLUE, LEAD, OUTPUT, RED, TILE, advance_to, assert_rests, boundary, manual_compositor, millis,
    open_and_commit, run_armed_deadlines,
};

const GREEN: u32 = 0xFF_00_FF_00;
const WHITE: u32 = 0xFF_FF_FF_FF;

/// Which of the buffers committed next are not drawn yet, in the order of their commits: those past
/// what was said are drawn.
#[derive(Clone)]
pub(crate) struct Drawings(Rc<RefCell<VecDeque<Option<OwnedFd>>>>);

/// A buffer's drawing, not done until told.
pub(crate) struct Drawing(OwnedFd);

impl Drawings {
    pub(crate) fn of(compositor: &mut Compositor) -> Drawings {
        let drawings = Drawings(Rc::default());
        let next = drawings.0.clone();
        compositor.set_fence_of_buffer(move |_| next.borrow_mut().pop_front().flatten());
        drawings
    }

    /// The next buffer committed, after those said already, is not drawn yet.
    pub(crate) fn next_is_late(&self) -> Drawing {
        let fence = eventfd(0, EventfdFlags::CLOEXEC).expect("an eventfd");
        let copy = fence.try_clone().expect("a copy of it");
        self.0.borrow_mut().push_back(Some(copy));
        Drawing(fence)
    }

    fn next_is_done(&self) {
        self.0.borrow_mut().push_back(None);
    }
}

impl Drawing {
    pub(crate) fn done(&self) {
        rustix::io::write(&self.0, &1u64.to_ne_bytes()).expect("the fence is signalled");
    }
}

/// The colour, as a client writes it, in the middle of the lone window, away from its subsurfaces.
fn shown(compositor: &mut Compositor) -> u32 {
    let [red, green, blue, alpha] = pixel(compositor, 900, 900);
    u32::from_be_bytes([alpha, red, green, blue])
}

/// The colour in the middle of a subsurface of 50 pixels at (10, 10) in the lone window.
fn shown_on_subsurface(compositor: &mut Compositor) -> u32 {
    // (16 + 10 + 25) logical units, at scale 1.5.
    let [red, green, blue, alpha] = pixel(compositor, 76, 76);
    u32::from_be_bytes([alpha, red, green, blue])
}

/// A window of `RED` on screen, everything at rest.
fn red_window(compositor: &mut Compositor, client: &mut Client) -> usize {
    let window = open_and_commit(compositor, client, RED);
    settle(compositor, client);
    assert_eq!(shown(compositor), RED);
    window
}

/// Runs what is due, and lets the client read what came.
fn settle(compositor: &mut Compositor, client: &mut Client) {
    client.roundtrip(compositor);
    run_armed_deadlines(compositor);
    client.roundtrip(compositor);
}

fn attach_to(client: &mut Client, surface: &WlSurface, side: i32, colour: u32) {
    client.attach_pixels_to(surface, side, side, &vec![colour; (side * side) as usize]);
}

/// How many times each buffer the client attached came back, and that none came back twice.
fn released(client: &Client) -> usize {
    let mut ids: Vec<_> = client.state.released.iter().map(Proxy::id).collect();
    let all = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), all, "a buffer released twice in a row");
    all
}

/// The milestone's: a fence held back holds no frame of Yuna's. The window shows its image before,
/// its callback and its feedback wait, another client's window is drawn at each boundary, and with
/// nothing else to do Yuna rests, the fence still held. Once the image is drawn, it shows at the
/// next boundary.
#[test]
fn a_drawing_not_done_holds_no_frame_and_shows_the_image_before() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let start = compositor.now();
    let late = open_and_commit(&mut compositor, &mut client, RED);
    let mut other = Client::connect(&mut compositor);
    let quick = open_and_commit(&mut compositor, &mut other, WHITE);
    advance_to(&mut compositor, &mut client, boundary(start, 1));
    assert_eq!(client.window(late).frames.len(), 1);

    let drawing = drawings.next_is_late();
    client.attach(late, TILE.0, TILE.1, BLUE);
    client.request_frame(late);
    client.request_feedback(late);
    client.commit(late);
    client.roundtrip(&mut compositor);
    assert_eq!(compositor.fences_waited(), 1);
    for k in 2..6 {
        other.attach(quick, TILE.0, TILE.1, GREEN);
        other.request_frame(quick);
        other.commit(quick);
        other.roundtrip(&mut compositor);
        let drawn = compositor.counters().frames_drawn;
        advance_to(&mut compositor, &mut other, boundary(start, k));
        assert_eq!(compositor.counters().frames_drawn, drawn + 1);
        assert_eq!(
            other.window(quick).frames.last(),
            Some(&millis(boundary(start, k) - LEAD))
        );
        assert_eq!(shown(&mut compositor), RED);
    }
    client.roundtrip(&mut compositor);
    assert_eq!(client.window(late).frames.len(), 1);
    assert_eq!(client.window(late).feedback.len(), 1);
    assert_eq!(released(&client), 0);
    assert_rests(&mut compositor);

    drawing.done();
    let before = compositor.rest_counts().whole.wakes_by(Source::ClientFence);
    client.roundtrip(&mut compositor);
    assert_eq!(
        compositor.rest_counts().whole.wakes_by(Source::ClientFence),
        before + 1
    );
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_eq!(client.window(late).frames.len(), 2);
    assert_eq!(client.window(late).feedback.len(), 2);
    assert_eq!(compositor.fences_waited(), 0);
    assert_rests(&mut compositor);
}

/// A window's first image not drawn: the window opens once it is.
#[test]
fn a_window_opens_once_its_first_image_is_drawn() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let drawing = drawings.next_is_late();
    open_and_commit(&mut compositor, &mut client, RED);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.layout().window(WindowId(1)), None);
    assert_rests(&mut compositor);

    drawing.done();
    settle(&mut compositor, &mut client);
    assert!(compositor.layout().window(WindowId(1)).is_some());
    assert_eq!(shown(&mut compositor), RED);
    assert_rests(&mut compositor);
}

/// The commits of a surface keep their order: one whose image is drawn waits behind one whose image
/// is not, and both apply together, the first's buffer given back.
#[test]
fn a_later_image_drawn_first_waits_for_the_one_before() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let first = drawings.next_is_late();
    client.attach(window, TILE.0, TILE.1, GREEN);
    client.request_frame(window);
    client.commit(window);
    let second = drawings.next_is_late();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    second.done();
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), RED);

    first.done();
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_eq!(client.window(window).frames.len(), 2);
    assert_eq!(released(&client), 2, "red and green");
    assert_rests(&mut compositor);
}

/// A resize waits whole: the size the window committed changes with its image, not before.
#[test]
fn a_resize_waits_with_its_image() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let size = |compositor: &Compositor| {
        let placed = compositor.layout().arrange(OUTPUT).expect("the output");
        placed[0].rect
    };
    let before = size(&compositor);
    let drawing = drawings.next_is_late();
    client.set_min_size(window, TILE.0 + 200, 0);
    client.set_window_geometry(window, (0, 0), (TILE.0 + 200, TILE.1));
    client.attach(window, TILE.0 + 200, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(size(&compositor), before);
    assert_eq!(shown(&mut compositor), RED);

    drawing.done();
    settle(&mut compositor, &mut client);
    assert!(size(&compositor).w > before.w, "{:?}", size(&compositor));
    assert_eq!(shown(&mut compositor), BLUE);
}

/// A synchronised subsurface's image not drawn holds the commit of its window that takes it: both
/// show together.
#[test]
fn a_synchronised_subsurfaces_drawing_holds_its_window() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);
    client.subsurface(sub).role.set_sync();

    let drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), RED);
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);

    drawing.done();
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_eq!(shown_on_subsurface(&mut compositor), WHITE);
    assert_rests(&mut compositor);
}

/// A synchronised subsurface that commits again before its window: its image before can never show,
/// and no longer holds the window.
#[test]
fn an_image_replaced_before_its_window_commits_holds_nothing() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let surface = client.subsurface(sub).surface.clone();
    let mut never = Vec::new();
    for _ in 0..40 {
        never.push(drawings.next_is_late());
        attach_to(&mut client, &surface, 50, BLUE);
        surface.commit();
        client.roundtrip(&mut compositor);
        assert_eq!(compositor.fences_waited(), 1);
    }
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.fences_waited(), 0);
    assert_eq!(shown_on_subsurface(&mut compositor), WHITE);
}

/// A window waits for its synchronised subsurface, which is destroyed, and another surface commits
/// in the same round: the window's image shows, and its callback comes, though its commit applied
/// within that other request.
#[test]
fn a_commit_freed_within_another_surfaces_request_is_not_lost() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let other = open_and_commit(&mut compositor, &mut client, WHITE);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let frames = client.window(window).frames.len();

    let _never = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.request_frame(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), RED);

    let role = client.subsurface(sub).role.clone();
    role.destroy();
    surface.destroy();
    client.commit(other);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_eq!(client.window(window).frames.len(), frames + 1);
    assert_eq!(compositor.fences_waited(), 0);
    assert_rests(&mut compositor);
}

/// The same with no other request: the window's commit applies at the end of the round.
#[test]
fn a_subsurface_destroyed_while_it_waits_frees_its_window() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let _never = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.destroy();
    surface.destroy();
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_rests(&mut compositor);
}

/// A subsurface that waits, then is made synchronised: its image shows once drawn, with no commit
/// of its parent's, since it was committed on its own.
#[test]
fn a_subsurface_made_synchronised_while_it_waits_shows_its_image() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    let before = released(&client);
    let drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.subsurface(sub).role.set_sync();
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);

    drawing.done();
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), WHITE);
    assert_eq!(released(&client), before + 1, "the green one");
    assert_rests(&mut compositor);
}

/// A subsurface that committed while synchronised keeps its place, ahead of its own synchronised
/// child, in the commit it makes once desynchronised; freed together with another window's, that
/// commit still shows the child's image.
#[test]
fn a_nested_subsurfaces_image_shows_whatever_order_its_commit_applies_in() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let other = open_and_commit(&mut compositor, &mut client, WHITE);
    settle(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    let middle = client.subsurface(sub).surface.clone();
    let child = client.add_subsurface_to(&middle, (0, 0));
    client.subsurface(child).role.set_sync();
    middle.commit();
    settle(&mut compositor, &mut client);

    client.subsurface(sub).role.set_sync();
    middle.commit();
    client.subsurface(sub).role.set_desync();
    let drawing = drawings.next_is_late();
    let top = client.subsurface(child).surface.clone();
    attach_to(&mut client, &top, 50, BLUE);
    top.commit();
    middle.commit();
    let others = drawings.next_is_late();
    client.attach(other, TILE.0, TILE.1, GREEN);
    client.commit(other);
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);

    drawing.done();
    others.done();
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), BLUE);
    assert_rests(&mut compositor);
}

/// A window unmapped while an image of it waits closes at once; what its client asks for its next
/// opening, fullscreen here, is that opening's, which gets its first configure.
#[test]
fn a_window_unmapped_while_it_waits_closes_and_opens_again() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let _never = drawings.next_is_late();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    client.unmap(window);
    client.set_fullscreen(window, true);
    let configures = client.window(window).configures.len();
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.layout().window(WindowId(1)), None);
    assert_eq!(compositor.fences_waited(), 0);
    assert_eq!(client.window(window).configures.len(), configures + 1);
    let asked = client
        .window(window)
        .configures
        .last()
        .expect("one")
        .clone();
    assert_eq!((asked.width, asked.height), (2560, 1440));

    client.ack(window);
    client.attach(window, asked.width, asked.height, GREEN);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), GREEN);
    assert_rests(&mut compositor);
}

/// A popup asked on a window whose first image is not drawn is placed, not dismissed: the window
/// opens then.
#[test]
fn a_popup_opens_on_a_window_that_waits_to_open() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let _never = drawings.next_is_late();
    let window = open_and_commit(&mut compositor, &mut client, RED);
    assert_eq!(compositor.layout().window(WindowId(1)), None);
    let placement = Placement::below_right((200, 100), (10, 10, 1, 1));
    let popup = client.open_popup(&mut compositor, Parent::Window(window), placement);
    assert!(compositor.layout().window(WindowId(1)).is_some());
    assert_eq!(client.popup(popup).configures.len(), 1);
    assert!(!client.popup(popup).done);
}

/// A dialog drawn before its parent's first image opens as its parent's dialog.
#[test]
fn a_dialog_drawn_before_its_parent_opens_beside_it() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let _never = drawings.next_is_late();
    let parent = open_and_commit(&mut compositor, &mut client, RED);
    let dialog = client.open_window(&mut compositor);
    client.set_parent(dialog, parent);
    client.ack(dialog);
    client.attach(dialog, 300, 200, BLUE);
    client.commit(dialog);
    settle(&mut compositor, &mut client);
    let opened = compositor
        .layout()
        .window(WindowId(2))
        .expect("the dialog is the second window");
    assert!(opened.floating, "a dialog floats: {opened:?}");
}

/// A toplevel destroyed while an image of it waits: its window closes, and nothing of it is left.
#[test]
fn a_toplevel_destroyed_while_it_waits_leaves_nothing() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let _never = drawings.next_is_late();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    client.close(window);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.layout().window(WindowId(1)), None);
    assert_eq!(compositor.fences_waited(), 0);
    assert_rests(&mut compositor);
}

/// A surface destroyed while images of it wait: every one of its buffers comes back, whether it was
/// shown, waiting, or attached and not committed.
#[test]
fn a_surface_destroyed_while_it_waits_gives_every_buffer_back() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let mut late = Vec::new();
    for colour in [GREEN, BLUE, WHITE] {
        late.push(drawings.next_is_late());
        client.attach(window, TILE.0, TILE.1, colour);
        client.commit(window);
    }
    client.attach(window, TILE.0, TILE.1, RED);
    client.roundtrip(&mut compositor);
    assert_eq!((released(&client), compositor.fences_waited()), (0, 3));
    client.destroy_surface(window);
    settle(&mut compositor, &mut client);
    assert_eq!(released(&client), 5);
    assert_eq!(compositor.fences_waited(), 0);
    assert_rests(&mut compositor);
}

/// A client that leaves while its commits wait: nothing of it is left, and the others go on.
#[test]
fn a_client_that_leaves_while_it_waits_leaves_nothing() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut leaving = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut leaving);
    let drawing = drawings.next_is_late();
    leaving.attach(window, TILE.0, TILE.1, BLUE);
    leaving.commit(window);
    leaving.roundtrip(&mut compositor);
    let mut staying = Client::connect(&mut compositor);
    drop(leaving);
    // Its drawing ends in the round in which it is seen gone.
    drawing.done();
    settle(&mut compositor, &mut staying);
    assert_eq!(compositor.fences_waited(), 0);
    let opened = open_and_commit(&mut compositor, &mut staying, GREEN);
    settle(&mut compositor, &mut staying);
    assert_eq!(staying.window(opened).frames.len(), 1);
    assert_eq!(shown(&mut compositor), GREEN);
    assert_rests(&mut compositor);
}

/// A surface that commits without end while nothing it draws is ever done keeps 32 commits waiting:
/// the next one lets them go. Another window of the same client still waits.
#[test]
fn a_surface_with_too_many_commits_waiting_no_longer_waits() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let flooding = red_window(&mut compositor, &mut client);
    let waiting = open_and_commit(&mut compositor, &mut client, WHITE);
    settle(&mut compositor, &mut client);
    let mut late = vec![drawings.next_is_late()];
    client.attach(waiting, TILE.0, TILE.1, GREEN);
    client.commit(waiting);
    for _ in 0..32 {
        late.push(drawings.next_is_late());
        client.attach(flooding, 40, 40, GREEN);
        client.commit(flooding);
    }
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.fences_waited(), 33);
    client.attach(flooding, TILE.0, TILE.1, BLUE);
    client.commit(flooding);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.fences_waited(), 1);
    assert_eq!(shown(&mut compositor), BLUE);
    assert_eq!(released(&client), 33, "all of the flood but the last");
}

/// A client whose surfaces have 256 commits waiting together: each surface that commits lets its own
/// go, and the others keep theirs.
#[test]
fn a_client_with_too_many_commits_waiting_lets_go_those_of_the_surface_that_commits() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let subsurfaces: Vec<WlSurface> = (0..16)
        .map(|_| {
            let sub = client.add_subsurface(window);
            client.subsurface(sub).surface.clone()
        })
        .collect();
    client.commit(window);
    settle(&mut compositor, &mut client);
    let mut late = Vec::new();
    for _ in 0..16 {
        for surface in &subsurfaces {
            late.push(drawings.next_is_late());
            attach_to(&mut client, surface, 4, BLUE);
            surface.commit();
        }
    }
    client.roundtrip(&mut compositor);
    assert_eq!(compositor.fences_waited(), 256);
    late.push(drawings.next_is_late());
    attach_to(&mut client, &subsurfaces[3], 4, WHITE);
    subsurfaces[3].commit();
    client.roundtrip(&mut compositor);
    assert_eq!(compositor.fences_waited(), 240);
}

/// The record of a seat's commits gives one that waited for its image at the time it applied, in the
/// frame that shows it.
#[test]
fn a_commit_that_waited_is_recorded_when_it_applies() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let asked = compositor.now();
    let drawing = drawings.next_is_late();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    client.roundtrip(&mut compositor);
    let waited = Duration::from_millis(50);
    compositor.advance(waited).expect("the manual clock moves");
    drawing.done();
    settle(&mut compositor, &mut client);
    let limits = PageLimits {
        frames: 64,
        records: 256,
    };
    let page = compositor
        .frames(OWNER_SEAT, OUTPUT, 0, limits)
        .expect("the frames");
    let last = page.commits.last().expect("a commit");
    assert_eq!(last.time, asked + waited);
    let frame = page.frames.last().expect("a frame");
    assert!(frame.commits.contains(&last.number));
    assert!(frame.drawn >= Some(last.time));
}

/// A buffer said drawn is not waited for, nor anything after it.
#[test]
fn an_image_drawn_already_applies_with_its_request() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    drawings.next_is_done();
    drawings.next_is_late().done();
    for colour in [GREEN, BLUE] {
        client.attach(window, TILE.0, TILE.1, colour);
        client.commit(window);
        client.roundtrip(&mut compositor);
        assert_eq!(compositor.fences_waited(), 0);
        settle(&mut compositor, &mut client);
        assert_eq!(shown(&mut compositor), colour);
    }
}

/// A subsurface destroyed, or its surface, with nothing else asked, leaves the screen: its window
/// is drawn again without it.
#[test]
fn a_subsurface_destroyed_leaves_the_screen() {
    for surface_first in [false, true] {
        let mut compositor = manual_compositor();
        let mut client = Client::connect(&mut compositor);
        let window = red_window(&mut compositor, &mut client);
        let sub = client.add_subsurface(window);
        client.commit(window);
        settle(&mut compositor, &mut client);
        assert_eq!(shown_on_subsurface(&mut compositor), GREEN);
        if surface_first {
            client.subsurface(sub).surface.destroy();
        } else {
            client.subsurface(sub).role.destroy();
        }
        settle(&mut compositor, &mut client);
        assert_eq!(shown_on_subsurface(&mut compositor), RED);
    }
}

/// A window's commit waits for its synchronised subsurface's image; the client then takes the
/// subsurface's buffer away (attach nothing, commit), and asks nothing more: it waits for the
/// window's frame callback.
#[test]
fn a_subsurface_emptied_while_its_window_waits_for_it() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let frames = client.window(window).frames.len();

    let drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.request_frame(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), RED);
    assert_eq!(compositor.fences_waited(), 1);

    surface.attach(None, 0, 0);
    surface.commit();
    settle(&mut compositor, &mut client);
    drawing.done();
    settle(&mut compositor, &mut client);
    compositor.advance(Duration::from_secs(5)).expect("moves");
    settle(&mut compositor, &mut client);
    assert_eq!(
        client.window(window).frames.len(),
        frames + 1,
        "the callback"
    );
    assert_eq!(shown(&mut compositor), BLUE);
}

/// A window's commit waits for the image of a subsurface of its subsurface; the one between is
/// destroyed, and the lower one commits once more. Its client then waits for the window's callback.
#[test]
fn an_orphan_that_commits_again_while_its_window_waits_for_it() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    let middle = client.subsurface(sub).surface.clone();
    let child = client.add_subsurface_to(&middle, (0, 0));
    middle.commit();
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    client.subsurface(child).role.set_sync();
    let frames = client.window(window).frames.len();

    let drawing = drawings.next_is_late();
    let low = client.subsurface(child).surface.clone();
    attach_to(&mut client, &low, 50, WHITE);
    low.commit();
    middle.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.request_frame(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(shown(&mut compositor), RED);
    assert_eq!(compositor.fences_waited(), 1);

    client.subsurface(sub).role.destroy();
    middle.destroy();
    settle(&mut compositor, &mut client);
    low.commit();
    settle(&mut compositor, &mut client);
    drawing.done();
    settle(&mut compositor, &mut client);
    compositor.advance(Duration::from_secs(5)).expect("moves");
    settle(&mut compositor, &mut client);
    assert_eq!(
        client.window(window).frames.len(),
        frames + 1,
        "the callback"
    );
    assert_eq!(shown(&mut compositor), BLUE);
}

/// A synchronised subsurface commits an image not drawn, then commits again with no new image: a
/// move, a callback, a viewport. Its image is still the one that will show, so it still holds.
#[test]
fn a_synchronised_subsurface_that_commits_again_without_an_image() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();

    let _drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.roundtrip(&mut compositor);
    assert_eq!(compositor.fences_waited(), 1);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    assert_eq!(
        compositor.fences_waited(),
        1,
        "the image not drawn still holds"
    );
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);
}

/// A window whose client minimises it right after its first image, drawn late or not.
fn minimised_at_start(late: bool) -> bool {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let drawing = late.then(|| drawings.next_is_late());
    let window = open_and_commit(&mut compositor, &mut client, RED);
    client.set_minimized(window);
    client.roundtrip(&mut compositor);
    if let Some(drawing) = drawing {
        drawing.done();
    }
    settle(&mut compositor, &mut client);
    let info = compositor.layout().window(WindowId(1)).expect("it opened");
    info.minimised
}

#[test]
fn a_window_minimised_right_after_its_first_image() {
    assert!(minimised_at_start(false), "drawn at once");
    assert!(minimised_at_start(true), "drawn late");
}

/// A synchronised subsurface that holds its window's commit leaves the window (`wl_subsurface`
/// destroyed, its surface kept); then the window is unmapped and opened again.
#[test]
fn a_window_unmapped_behind_a_subsurface_that_left_it() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.destroy();
    settle(&mut compositor, &mut client);

    client.unmap(window);
    client.set_fullscreen(window, true);
    client.commit(window);
    settle(&mut compositor, &mut client);
    let open = compositor.layout().window(WindowId(1)).is_some();
    drawing.done();
    settle(&mut compositor, &mut client);
    assert!(!open, "a window unmapped closes at once");
}

/// The same, its toplevel destroyed, and another made on its surface.
#[test]
fn a_toplevel_made_again_behind_a_subsurface_that_left() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.attach(window, TILE.0, TILE.1, BLUE);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.destroy();
    client.unmap(window);
    client.close(window);
    settle(&mut compositor, &mut client);
    assert_eq!(compositor.layout().window(WindowId(1)), None);
    let again = client
        .create_second_toplevel(window, false)
        .expect("a toplevel on the same surface");
    client.commit(again);
    client.roundtrip(&mut compositor);
    drawing.done();
    settle(&mut compositor, &mut client);
    assert!(
        compositor.layout().window(WindowId(2)).is_none(),
        "no window opens before its client answered its first configure"
    );
    assert_eq!(client.window(again).configures.len(), 1);
}

/// The first configure of a dialog whose parent's first image is drawn at once, or late.
fn dialogs_first_configure(late: bool) -> crate::client::Configure {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let _drawing = late.then(|| drawings.next_is_late());
    let parent = open_and_commit(&mut compositor, &mut client, RED);
    // As a toolkit does: the parent told, then the initial commit.
    let dialog = client.create_window();
    client.set_parent(dialog, parent);
    client.commit(dialog);
    settle(&mut compositor, &mut client);
    client.window(dialog).configures[0].clone()
}

#[test]
fn a_dialog_is_first_told_the_size_of_a_dialog() {
    let at_once = dialogs_first_configure(false);
    let late = dialogs_first_configure(true);
    assert_eq!((late.width, late.height), (at_once.width, at_once.height));
}

/// A menu whose first image is drawn late, and its submenu drawn at once.
#[test]
fn a_submenu_never_shows_before_its_menu() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let _drawing = drawings.next_is_late();
    let size = (200, 100);
    let menu = client.map_popup(
        &mut compositor,
        Parent::Window(window),
        Placement::below_right(size, (300, 300, 1, 1)),
        BLUE,
    );
    assert_eq!(compositor.fences_waited(), 1);
    client.map_popup(
        &mut compositor,
        Parent::Popup(menu),
        Placement::below_right(size, (100, 10, 1, 1)),
        WHITE,
    );
    settle(&mut compositor, &mut client);
    let whole = yuna_types::PixelRect {
        x: 0,
        y: 0,
        width: 2560,
        height: 1440,
    };
    let pixels = compositor.read_pixels(OUTPUT, whole).expect("the output");
    let of = |colour: [u8; 4]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == colour)
            .count()
    };
    let (menus, submenus) = (of([0, 0, 255, 255]), of([255, 255, 255, 255]));
    assert!(submenus == 0 || menus > 0, "a submenu without its menu");
}

/// A menu closed before its first image is drawn, its surface kept: nothing waits for that image any
/// more, and what the surface becomes next does not wait behind it.
#[test]
fn the_image_of_a_closed_menu_is_waited_for_no_more() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let _never = drawings.next_is_late();
    let placement = Placement::below_right((200, 100), (300, 300, 1, 1));
    let menu = client.map_popup(&mut compositor, Parent::Window(window), placement, BLUE);
    assert_eq!(compositor.fences_waited(), 1);
    client.destroy_popup_role(menu);
    client.roundtrip(&mut compositor);
    assert_eq!(compositor.fences_waited(), 0);
    settle(&mut compositor, &mut client);
    assert_rests(&mut compositor);
}

/// A synchronised subsurface commits an image not drawn, is desynchronised, and commits again with
/// no new image: the image not drawn is what shows.
#[test]
fn a_desynchronised_subsurface_that_commits_again_without_an_image() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let sub = client.add_subsurface(window);
    client.commit(window);
    settle(&mut compositor, &mut client);
    client.subsurface(sub).role.set_sync();
    let _drawing = drawings.next_is_late();
    let surface = client.subsurface(sub).surface.clone();
    attach_to(&mut client, &surface, 50, WHITE);
    surface.commit();
    client.subsurface(sub).role.set_desync();
    surface.commit();
    settle(&mut compositor, &mut client);
    assert_eq!(shown_on_subsurface(&mut compositor), GREEN);
}

/// Six hundred synchronised subsurfaces, each with an image not drawn that no parent takes.
#[test]
fn a_client_holds_at_most_512_fences() {
    let mut compositor = manual_compositor();
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    let window = red_window(&mut compositor, &mut client);
    let mut late = Vec::new();
    for _ in 0..600 {
        let sub = client.add_subsurface(window);
        client.subsurface(sub).role.set_sync();
        let surface = client.subsurface(sub).surface.clone();
        late.push(drawings.next_is_late());
        attach_to(&mut client, &surface, 4, BLUE);
        surface.commit();
        client.roundtrip(&mut compositor);
    }
    assert!(compositor.fences_waited() <= 512);
}

/// The surfaces of the sequences below: two windows, the first with a subsurface that has one of its
/// own, the second with one.
const SURFACES: usize = 5;
const WINDOWS: [usize; 2] = [0, 3];

/// What is left to see once every image is drawn: the output, how many frame callbacks each window
/// got, and how many buffers came back.
#[derive(Debug, PartialEq)]
struct End {
    pixels: Vec<u8>,
    callbacks: [usize; 2],
    released: usize,
}

/// A request on one of [`SURFACES`].
#[derive(Debug, Clone, Copy)]
enum Move {
    /// A commit, with an image drawn after this many more moves, or without.
    Commit {
        surface: usize,
        image: Option<usize>,
    },
    /// A subsurface attaches nothing and commits.
    Empty {
        surface: usize,
    },
    Synchronise {
        surface: usize,
        on: bool,
    },
    /// Of a subsurface, with its surface.
    Destroy {
        surface: usize,
    },
    /// A subsurface's `wl_subsurface` alone.
    Leave {
        surface: usize,
    },
    /// Of one that left.
    Join {
        surface: usize,
        window: usize,
        on: bool,
    },
    /// A window unmapped, then opened again.
    Reopen {
        window: usize,
        image: usize,
    },
}

fn moves(reopen: bool) -> impl Strategy<Value = Vec<Move>> {
    let image = || proptest::option::weighted(0.7, 0..8usize);
    let one = prop_oneof![
        12 => (0..SURFACES, image()).prop_map(|(surface, image)| Move::Commit { surface, image }),
        2 => (0..SURFACES).prop_map(|surface| Move::Empty { surface }),
        5 => (0..SURFACES, any::<bool>())
            .prop_map(|(surface, on)| Move::Synchronise { surface, on }),
        1 => (0..SURFACES).prop_map(|surface| Move::Destroy { surface }),
        2 => (0..SURFACES).prop_map(|surface| Move::Leave { surface }),
        3 => (0..SURFACES, 0..2usize, any::<bool>())
            .prop_map(|(surface, window, on)| Move::Join { surface, window, on }),
        (if reopen { 2 } else { 0 }) => (0..2usize, 0..8usize)
            .prop_map(|(window, image)| Move::Reopen { window, image }),
    ];
    prop::collection::vec(one, 1..40)
}

/// What becomes of the frames of the move of number `at`, when some are held: two moves in three end
/// with one in flight, or overdue.
fn held_at(at: usize) -> HeldFrames {
    [
        HeldFrames::InFlight,
        HeldFrames::InFlight,
        HeldFrames::Free,
        HeldFrames::Overdue,
        HeldFrames::Overdue,
        HeldFrames::Free,
    ][at % 6]
}

/// Runs `moves`, some with Yuna's own frames `held` ([`held_at`]); when `late`, fails if an image not
/// drawn is on the screen after any of them.
fn end_of(moves: &[Move], late: bool, held: bool) -> Result<End, TestCaseError> {
    let mode = yuna::OutputMode::new(480, 270, 60.0, 1.0).expect("a mode");
    let mut compositor = Compositor::new(yuna::Config {
        outputs: vec![mode],
        clock: yuna::ClockMode::Manual,
        listen: false,
        ..crate::checked()
    })
    .expect("the compositor starts");
    let drawings = Drawings::of(&mut compositor);
    let mut client = Client::connect(&mut compositor);
    // Each surface, its place among the client's subsurfaces, and whether it has a parent.
    let mut surfaces: Vec<Option<(WlSurface, Option<usize>, bool)>> = Vec::new();
    for subsurfaces in [2, 1] {
        let window = client.open_window(&mut compositor);
        client.ack(window);
        client.attach(window, 200, 200, WHITE);
        client.commit(window);
        client.roundtrip(&mut compositor);
        let mut parent = client.window(window).surface.clone();
        surfaces.push(Some((parent.clone(), None, true)));
        for _ in 0..subsurfaces {
            let sub = client.add_subsurface_to(&parent, (15, 15));
            parent.commit();
            parent = client.subsurface(sub).surface.clone();
            surfaces.push(Some((parent.clone(), Some(sub), true)));
        }
    }
    settle(&mut compositor, &mut client);

    let mut drawing: Vec<(usize, u32, Drawing)> = Vec::new();
    // The window each surface hangs from; the second subsurface from the first one until it leaves.
    let mut hangs_from = [Some(0usize), Some(0), None, Some(1), Some(1)];
    let mut second_hangs_from_first = true;
    // The surface of each image not drawn, and those let go as their window was unmapped.
    let mut of_image: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    let mut images = 0u32;
    let mut next_colour = || {
        images += 1;
        0xFF_00_00_00 | (images * 5) << 16 | (images * 11 % 256) << 8 | (images * 19 % 256)
    };
    let whole = yuna_types::PixelRect {
        x: 0,
        y: 0,
        width: 480,
        height: 270,
    };
    for (now, one) in moves.iter().enumerate() {
        if held {
            compositor.hold_frames(held_at(now));
        }
        match *one {
            Move::Commit { surface, image } => {
                let Some((wl_surface, sub, _)) = surfaces[surface].clone() else {
                    continue;
                };
                if let Some(moves) = image {
                    let colour = next_colour();
                    if late {
                        drawing.push((now + moves, colour, drawings.next_is_late()));
                        of_image.insert(colour, surface);
                    }
                    attach_to(
                        &mut client,
                        &wl_surface,
                        if sub.is_some() { 60 } else { 200 },
                        colour,
                    );
                }
                if let Some(window) = WINDOWS.iter().position(|&window| window == surface) {
                    client.request_frame(window);
                }
                wl_surface.commit();
            }
            Move::Empty { surface } => {
                if let Some((wl_surface, Some(_), _)) = &surfaces[surface] {
                    wl_surface.attach(None, 0, 0);
                    wl_surface.commit();
                }
            }
            Move::Synchronise { surface, on } => {
                if let Some((_, Some(sub), true)) = surfaces[surface] {
                    let role = &client.subsurface(sub).role;
                    if on {
                        role.set_sync()
                    } else {
                        role.set_desync()
                    }
                }
            }
            Move::Destroy { surface } => {
                if matches!(surfaces[surface], Some((_, Some(_), _)))
                    && let Some((wl_surface, Some(sub), joined)) = surfaces[surface].take()
                {
                    if joined {
                        client.subsurface(sub).role.destroy();
                    }
                    wl_surface.destroy();
                }
            }
            Move::Leave { surface } => {
                if let Some((_, Some(sub), joined @ true)) = &mut surfaces[surface] {
                    client.subsurface(*sub).role.destroy();
                    *joined = false;
                    hangs_from[surface] = None;
                    second_hangs_from_first &= surface != 2;
                }
            }
            Move::Join {
                surface,
                window,
                on,
            } => {
                let parent = client.window(window).surface.clone();
                if let Some((wl_surface, Some(sub), joined @ false)) = &mut surfaces[surface] {
                    client.join_subsurface(*sub, &parent, on);
                    // Its place is its own state in Smithay, applied with its own commit.
                    wl_surface.commit();
                    *joined = true;
                    hangs_from[surface] = Some(window);
                    // A new subsurface is its parent's from the parent's next commit on.
                    parent.commit();
                }
            }
            Move::Reopen { window, image } => {
                // ADR-0211: a window unmapped lets the waits of its whole tree go.
                of_image.retain(|_, surface| {
                    let under = if *surface == 2 && second_hangs_from_first {
                        hangs_from[1]
                    } else {
                        hangs_from[*surface]
                    };
                    under != Some(window)
                });
                client.unmap(window);
                client.commit(window);
                client.roundtrip(&mut compositor);
                client.ack(window);
                let colour = next_colour();
                if late {
                    drawing.push((now + image, colour, drawings.next_is_late()));
                }
                client.attach(window, 200, 200, colour);
                client.commit(window);
            }
        }
        settle(&mut compositor, &mut client);
        if late {
            let pixels = compositor.read_pixels(OUTPUT, whole).expect("the output");
            let seen: std::collections::HashSet<u32> = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u32::from_be_bytes([p[3], p[0], p[1], p[2]]))
                .collect();
            for (_, colour, _) in &drawing {
                if !of_image.contains_key(colour) {
                    continue;
                }
                prop_assert!(
                    !seen.contains(colour),
                    "after move {now}, {one:?}: an image not drawn ({colour:x}) is shown"
                );
            }
        }
        drawing.retain(|(due, _, drawing)| {
            if *due <= now {
                drawing.done();
            }
            *due > now
        });
    }
    for (_, _, drawing) in &drawing {
        drawing.done();
    }
    compositor.hold_frames(HeldFrames::Free);
    settle(&mut compositor, &mut client);
    // One whose parent is gone, or that has none, is not shown.
    let middle_is_shown = matches!(surfaces[1], Some((_, _, true)));
    for at in [1, 2, 4] {
        let orphan = at == 2 && second_hangs_from_first && !middle_is_shown;
        if let Some((wl_surface, _, joined)) = &surfaces[at]
            && (!joined || orphan)
        {
            wl_surface.destroy();
        }
    }
    settle(&mut compositor, &mut client);
    prop_assert_eq!(compositor.fences_waited(), 0);
    assert_rests(&mut compositor);
    Ok(End {
        pixels: compositor.read_pixels(OUTPUT, whole).expect("the output"),
        callbacks: [0, 1].map(|window| client.window(window).frames.len()),
        released: released(&client),
    })
}

fn cases() -> ProptestConfig {
    ProptestConfig {
        // `PROPTEST_CASES=<n>` runs more, as in `random_requests.rs`.
        cases: std::env::var("PROPTEST_CASES")
            .ok()
            .and_then(|cases| cases.parse().ok())
            .unwrap_or(32),
        // Beside this file.
        failure_persistence: Some(Box::new(
            proptest::test_runner::FileFailurePersistence::WithSource("proptest-regressions"),
        )),
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(cases())]

    /// Whatever two windows and their subsurfaces ask, in whatever order, and however late their
    /// images are: none is on the screen before it is drawn, and once all are, everything is as if
    /// they had been drawn at once.
    #[test]
    fn late_images_end_as_images_drawn_at_once(moves in moves(false)) {
        let (late, at_once) = (end_of(&moves, true, false)?, end_of(&moves, false, false)?);
        prop_assert_eq!(late, at_once);
    }

    /// Whatever two windows ask while the GPU draws Yuna's frames, or while one is overdue: once all
    /// are drawn, the output shows what it would have had each been drawn at once, and every buffer
    /// has gone back to its client.
    #[test]
    fn frames_held_end_as_frames_drawn_at_once(moves in moves(false)) {
        let (late, at_once) = (end_of(&moves, false, true)?, end_of(&moves, false, false)?);
        prop_assert!(late.pixels == at_once.pixels, "the output differs");
        prop_assert_eq!(late.released, at_once.released);
    }

    /// With windows that close and open again, nothing not drawn shows either. Their order may
    /// differ, so the ends are not compared.
    #[test]
    fn windows_opened_again_show_nothing_undrawn(moves in moves(true)) {
        end_of(&moves, true, false)?;
    }
}
