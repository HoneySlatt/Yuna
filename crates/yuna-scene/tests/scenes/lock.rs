//! The lock, a state of the scene (ADR-0133, ADR-0108): every view, new ones included, draws only
//! Yuna's nodes marked shown while locked, black elsewhere from the first list, before its filter;
//! every list latched while locked says so; only Yuna's own nodes may be marked.

use yuna_scene::{Filter, NodeId, Owner, Refusal, ZOrder};
use yuna_types::Rect;

use crate::common::{
    Stage, config, damage_rects, entry_of, give_back, in_rects, latch, latch_and_return,
    latch_unchanged,
};

/// A scene as a session has it: a client's window, the output's lock group (Yuna's, marked
/// shown while locked, holding `locker` surfaces) and the cursors' group (Yuna's, marked shown
/// while locked and as cursors, holding a pointer), both in front.
struct Session {
    stage: Stage,
    window: NodeId,
    window_surface: NodeId,
    lock: NodeId,
    pointer: NodeId,
}

fn yuna_group(stage: &mut Stage, parent: NodeId, place: Rect) -> NodeId {
    let node = stage.scene.new_node_id(Owner::Yuna);
    stage.batch.create_group(node, Some(parent), ZOrder::Top);
    stage.place(node, place);
    node
}

fn session() -> Session {
    let mut stage = Stage::new();
    let root = stage.root;
    let window = stage.group(root, Rect::new(100.0, 100.0, 200.0, 100.0));
    stage.batch.set_snaps_corner(window, true);
    let window_surface = stage.surface(window, Rect::new(0.0, 0.0, 200.0, 100.0), 1, (200, 100));
    let lock = yuna_group(&mut stage, root, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.batch.set_shown_locked(lock, true);
    let cursors = yuna_group(&mut stage, root, Rect::new(0.0, 0.0, 1_000.0, 1_000.0));
    stage.batch.set_shown_locked(cursors, true);
    stage.batch.set_cursor(cursors, true);
    let pointer = stage.surface(cursors, Rect::new(40.0, 40.0, 24.0, 24.0), 9, (24, 24));
    stage.apply();
    Session {
        stage,
        window,
        window_surface,
        lock,
        pointer,
    }
}

/// The locker's surface over the whole output, under the lock group.
fn locker(session: &mut Session) -> NodeId {
    let lock = session.lock;
    session.stage.surface(
        lock,
        Rect::new(0.0, 0.0, 1_000.0, 1_000.0),
        5,
        (1_000, 1_000),
    )
}

fn lock(session: &mut Session, locked: bool) {
    session.stage.batch.set_locked(locked);
    session.stage.apply();
}

#[test]
fn a_locked_scene_shows_black_and_the_cursor_before_the_locker_draws() {
    let mut session = session();
    let output = session.stage.view(1_000, 1_000, 120);
    let before = latch(&mut session.stage.scene, output, 1);
    assert!(!before.locked());
    assert!(entry_of(&before, session.window_surface).is_some());
    give_back(&mut session.stage.scene, before);

    lock(&mut session, true);
    let list = latch(&mut session.stage.scene, output, 2);
    assert!(list.locked());
    let drawn: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
    assert_eq!(
        drawn,
        vec![session.pointer],
        "the cursor alone, black under it"
    );
    assert!(
        in_rects(&damage_rects(&list), 150, 150),
        "where the window was turns black"
    );
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_locked_scene_shows_the_lockers_surface_and_nothing_of_the_session() {
    let mut session = session();
    lock(&mut session, true);
    let surface = locker(&mut session);
    session.stage.apply();
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(list.locked());
    assert!(entry_of(&list, surface).is_some());
    assert!(entry_of(&list, session.pointer).is_some());
    assert!(entry_of(&list, session.window_surface).is_none());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_view_added_while_locked_is_locked_from_its_first_list() {
    let mut session = session();
    lock(&mut session, true);
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(list.locked());
    assert!(entry_of(&list, session.window_surface).is_none());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn the_lock_applies_before_a_captures_filter() {
    let mut session = session();
    let surface = locker(&mut session);
    lock(&mut session, true);
    let mut capture = config(session.stage.root, 1_000, 1_000, 120);
    capture.filter = Filter {
        blank_never_captured: true,
        cursors: false,
    };
    let capture = session.stage.scene.add_view(capture).expect("a capture");
    let list = latch(&mut session.stage.scene, capture, 1);
    assert!(list.locked());
    assert!(
        entry_of(&list, surface).is_some(),
        "captures see only the lock"
    );
    assert!(
        entry_of(&list, session.pointer).is_none(),
        "its filter still applies"
    );
    assert!(entry_of(&list, session.window_surface).is_none());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_view_rooted_at_a_window_shows_black_while_locked() {
    let mut session = session();
    let window = config(session.stage.root, 200, 100, 120);
    let window = session
        .stage
        .scene
        .add_view(yuna_scene::ViewConfig {
            root: session.window,
            ..window
        })
        .expect("a window's view");
    latch_and_return(&mut session.stage.scene, window, 1);
    lock(&mut session, true);
    let list = latch(&mut session.stage.scene, window, 2);
    assert!(list.locked());
    assert!(list.entries().is_empty());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn changes_of_the_session_under_the_lock_show_nothing() {
    let mut session = session();
    lock(&mut session, true);
    let output = session.stage.view(1_000, 1_000, 120);
    latch_and_return(&mut session.stage.scene, output, 1);

    let root = session.stage.root;
    let opened = session
        .stage
        .surface(root, Rect::new(0.0, 0.0, 500.0, 500.0), 7, (500, 500));
    session
        .stage
        .place(session.window, Rect::new(600.0, 600.0, 200.0, 100.0));
    session.stage.apply();
    latch_unchanged(&mut session.stage.scene, output);
    let _ = opened;
}

#[test]
fn unlocking_shows_the_session_again() {
    let mut session = session();
    let surface = locker(&mut session);
    lock(&mut session, true);
    let output = session.stage.view(1_000, 1_000, 120);
    latch_and_return(&mut session.stage.scene, output, 1);

    lock(&mut session, false);
    let list = latch(&mut session.stage.scene, output, 2);
    assert!(!list.locked());
    assert!(entry_of(&list, session.window_surface).is_some());
    // The lock group stays in the tree, its locker's surface in front: the core destroys or
    // empties it at the unlock.
    assert!(entry_of(&list, surface).is_some());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_list_latched_before_the_lock_stays_unlocked_and_releases_its_buffers() {
    let mut session = session();
    let output = session.stage.view(1_000, 1_000, 120);
    let before = latch(&mut session.stage.scene, output, 1);
    lock(&mut session, true);
    assert!(!before.locked(), "what it drew was unlocked");
    let window_surface = session.window_surface;
    session.stage.batch.destroy(window_surface);
    session.stage.apply();
    let released = give_back(&mut session.stage.scene, before);
    assert_eq!(released, vec![yuna_types::BufferId(1)]);
}

#[test]
fn only_yunas_nodes_may_be_shown_while_locked() {
    let mut session = session();
    let window = session.window;
    session.stage.batch.set_shown_locked(window, true);
    assert_eq!(
        session.stage.try_apply(),
        Err(Refusal::NotYuna {
            index: 0,
            node: window
        })
    );
    lock(&mut session, true);
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(entry_of(&list, session.window_surface).is_none());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_marked_node_below_an_unmarked_group_stays_hidden_while_locked() {
    let mut session = session();
    let root = session.stage.root;
    let shell = yuna_group(
        &mut session.stage,
        root,
        Rect::new(0.0, 0.0, 1_000.0, 1_000.0),
    );
    let inner = yuna_group(
        &mut session.stage,
        shell,
        Rect::new(0.0, 0.0, 1_000.0, 1_000.0),
    );
    session.stage.batch.set_shown_locked(inner, true);
    let panel = session
        .stage
        .surface(inner, Rect::new(0.0, 0.0, 1_000.0, 30.0), 8, (1_000, 30));
    lock(&mut session, true);
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(entry_of(&list, panel).is_none());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_view_rooted_at_a_marked_node_shows_it_whole_while_locked() {
    let mut session = session();
    let surface = locker(&mut session);
    lock(&mut session, true);
    let lock_view = config(session.lock, 1_000, 1_000, 120);
    let lock_view = session.stage.scene.add_view(lock_view).expect("a view");
    let list = latch(&mut session.stage.scene, lock_view, 1);
    assert!(list.locked());
    assert!(entry_of(&list, surface).is_some());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn the_last_lock_of_a_batch_wins() {
    let mut session = session();
    session.stage.batch.set_locked(true);
    session.stage.batch.set_locked(false);
    session.stage.apply();
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(!list.locked());
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_refused_batch_does_not_lock() {
    let mut session = session();
    let window = session.window;
    session.stage.batch.set_locked(true);
    session.stage.batch.set_shown_locked(window, true);
    assert!(session.stage.try_apply().is_err());
    let output = session.stage.view(1_000, 1_000, 120);
    let list = latch(&mut session.stage.scene, output, 1);
    assert!(!list.locked(), "nothing of a refused batch applies");
    give_back(&mut session.stage.scene, list);
}

#[test]
fn a_lock_draws_every_views_next_list_whole_even_where_nothing_changes() {
    let mut stage = Stage::new();
    let root = stage.root;
    let lock = yuna_group(&mut stage, root, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.batch.set_shown_locked(lock, true);
    let fill = stage.fill(lock, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.apply();
    let output = stage.view(100, 100, 120);
    latch_and_return(&mut stage.scene, output, 7);

    stage.batch.set_locked(true);
    stage.apply();
    let list = latch(&mut stage.scene, output, 8);
    assert!(
        list.locked(),
        "the first frame after the lock is a locked list"
    );
    assert_eq!(list.damage(1), yuna_scene::Damage::Whole);
    assert!(entry_of(&list, fill).is_some());
    give_back(&mut stage.scene, list);

    stage.batch.set_locked(false);
    stage.apply();
    let list = latch(&mut stage.scene, output, 9);
    assert!(!list.locked());
    assert_eq!(list.damage(1), yuna_scene::Damage::Whole);
    give_back(&mut stage.scene, list);
}

#[test]
fn a_capture_copies_no_frame_latched_before_the_lock() {
    let mut stage = Stage::new();
    let root = stage.root;
    let lock = yuna_group(&mut stage, root, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.batch.set_shown_locked(lock, true);
    stage.fill(lock, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.apply();
    let output = stage.view(100, 100, 120);
    let mut capture = config(root, 100, 100, 120);
    capture.copies = Some(output);
    let capture = stage.scene.add_view(capture).expect("a capture");
    latch_and_return(&mut stage.scene, output, 7);

    stage.batch.set_locked(true);
    stage.apply();
    latch_and_return(&mut stage.scene, output, 8);
    let list = latch(&mut stage.scene, capture, 1);
    assert!(list.locked());
    assert_eq!(list.copy_of(), Some((output, yuna_types::FrameId(8))));
    give_back(&mut stage.scene, list);
}

#[test]
fn a_root_the_lock_hides_is_never_named_even_when_its_capture_blanks_it() {
    let mut stage = Stage::new();
    let root = stage.root;
    stage.batch.set_never_captured(root, true);
    let lock = yuna_group(&mut stage, root, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.batch.set_shown_locked(lock, true);
    stage.fill(lock, Rect::new(0.0, 0.0, 100.0, 100.0));
    stage.batch.set_locked(true);
    stage.apply();
    let mut capture = config(root, 100, 100, 120);
    capture.filter = Filter {
        blank_never_captured: true,
        cursors: true,
    };
    let capture = stage.scene.add_view(capture).expect("a capture");
    let list = latch(&mut stage.scene, capture, 1);
    assert!(list.locked());
    assert!(list.entries().is_empty(), "black: {:?}", list.entries());
    give_back(&mut stage.scene, list);
}
