//! What happens to an output's neighbours, the seat's active output and the workspaces when an
//! output comes, goes or changes mode, and where a window sent to a special workspace or to
//! another output lands.

use crate::harness::*;
use yuna_layout::{LayoutError, OpenOptions, Options, OutputConfig};
use yuna_types::{Direction, OutputId, Point, Size};

const THIRD: OutputId = OutputId(3);

/// The owner's seat with `MAIN`, `SIDE` and `THIRD`, each 1920 × 1080, side by side from the
/// origin.
fn three_outputs() -> Model {
    let mut m = Model::bare(Options::default());
    m.ok(|l| l.add_seat(OWNER));
    m.ok(|l| l.add_output(OWNER, MAIN, output(0.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_output(OWNER, THIRD, output(3840.0, 1920, 1080, 1.0)));
    m
}

/// A new mode for an output moves the seat's outputs on its right, by as much as its right edge
/// moved: bigger pushes them away, smaller draws them near; those on its left stay.
#[test]
fn an_output_changing_mode_moves_the_outputs_on_its_right_by_as_much() {
    let mut m = three_outputs();
    let left = OutputId(4);
    m.ok(|l| l.add_output(OWNER, left, output(-1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.configure_output(MAIN, 2560, 1440, scale(1.0)));
    assert_eq!(m.layout.output_rect(MAIN).unwrap().right(), 2560.0);
    assert_eq!(m.layout.output_rect(SIDE).unwrap().x, 2560.0);
    assert_eq!(m.layout.output_rect(THIRD).unwrap().x, 4480.0);
    assert_eq!(m.layout.output_rect(left).unwrap().x, -1920.0);
    m.ok(|l| l.configure_output(MAIN, 1280, 720, scale(1.0)));
    assert_eq!(m.layout.output_rect(SIDE).unwrap().x, 1280.0);
    assert_eq!(m.layout.output_rect(THIRD).unwrap().x, 3200.0);
    assert_eq!(m.layout.output_rect(left).unwrap().x, -1920.0);
}

/// Removing an output left of the seat's active output keeps that output active; removing one on
/// its right does too. Yuna's own rule, written on `Layout::remove_output`: its workspaces move to
/// the seat's active output. No local copy of niri's source exists to check it against, and no niri
/// test was read for it.
#[test]
fn removing_an_output_left_of_the_active_one_keeps_the_active_output() {
    let mut m = three_outputs();
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.open(1);
    m.ok(|l| l.remove_output(MAIN));
    assert_eq!(m.layout.active_output(OWNER), Some(SIDE));
    assert_eq!(m.info(1).output, Some(SIDE));
    m.ok(|l| l.remove_output(THIRD));
    assert_eq!(m.layout.active_output(OWNER), Some(SIDE));
}

/// Removing the active output makes the one that took its place the active one, or the one before
/// it when it was the last. Yuna's own rule, written on `Layout::remove_output` (no local copy of
/// niri's source exists to check it against, and no niri test was read for it).
#[test]
fn removing_the_active_output_makes_the_next_one_active() {
    let mut m = three_outputs();
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.open(1);
    m.ok(|l| l.remove_output(SIDE));
    assert_eq!(m.layout.active_output(OWNER), Some(THIRD));
    assert_eq!(m.info(1).output, Some(THIRD));
    // The last one removed while active: the one before it is active.
    m.ok(|l| l.remove_output(THIRD));
    assert_eq!(m.layout.active_output(OWNER), Some(MAIN));
    assert_eq!(m.info(1).output, Some(MAIN));
}

/// The workspace an output shows, taken back by the output it is at home on, gives way to
/// another workspace of the output it leaves: the one before it.
#[test]
fn a_workspace_shown_and_taken_back_by_its_home_output_leaves_the_one_before_it_shown() {
    let mut m = Model::bare(Options::default());
    m.ok(|l| l.add_seat(OWNER));
    m.ok(|l| l.add_output(OWNER, MAIN, output(0.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_workspace(OWNER, "mine", Some(MAIN)));
    m.ok(|l| l.add_workspace(OWNER, "away", Some(SIDE)));
    m.ok(|l| l.focus_output(OWNER, MAIN));
    m.open(1);
    m.ok(|l| l.remove_output(SIDE));
    m.ok(|l| l.focus_workspace(OWNER, "away"));
    let (names, shown) = m.workspaces(MAIN);
    assert_eq!(names[shown], "away");
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    let (names, shown) = m.workspaces(MAIN);
    assert_eq!(names, ["-", "mine"]);
    assert_eq!(shown, 1, "the workspace before it is shown");
    assert_eq!(m.workspaces(SIDE).0, ["away"]);
}

/// The same when it is the first workspace of the output it leaves: the one after it is shown.
#[test]
fn a_first_workspace_shown_and_taken_back_leaves_the_one_after_it_shown() {
    let mut m = Model::bare(Options::default());
    m.ok(|l| l.add_seat(OWNER));
    m.ok(|l| l.add_output(OWNER, MAIN, output(0.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_workspace(OWNER, "away", Some(SIDE)));
    m.ok(|l| l.remove_output(SIDE));
    // MAIN's own empty workspace goes once another is shown, leaving "away" first.
    m.ok(|l| l.focus_workspace(OWNER, "away"));
    let (names, shown) = m.workspaces(MAIN);
    assert_eq!((names[0].as_str(), shown), ("away", 0), "{names:?}");
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    assert_eq!(m.workspaces(SIDE).0, ["away"]);
    let (names, shown) = m.workspaces(MAIN);
    assert_eq!((names.len(), shown), (1, 0), "{names:?}");
}

/// A workspace that was on a removed output, now on another, and that a window is moved into there
/// takes that other output as its home: it does not go back when the first one returns.
#[test]
fn a_window_moved_into_a_workspace_that_waits_on_another_output_makes_it_stay() {
    let mut m = Model::bare(Options::default());
    m.ok(|l| l.add_seat(OWNER));
    m.ok(|l| l.add_output(OWNER, MAIN, output(0.0, 1920, 1080, 1.0)));
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.open(1);
    m.ok(|l| l.focus_output(OWNER, MAIN));
    m.ok(|l| l.remove_output(SIDE));
    assert_eq!(m.info(1).output, Some(MAIN));
    // Window 1's workspace is now the second of MAIN's; a window comes to it from the first.
    m.open(2);
    m.ok(|l| l.move_to_workspace_relative(OWNER, Direction::Down));
    assert_eq!(m.info(2).output, Some(MAIN));
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    assert_eq!(m.info(1).output, Some(MAIN));
    assert_eq!(m.info(2).output, Some(MAIN));
}

/// A window moved to a special workspace that does not exist yet while another special workspace
/// is shown on another output goes to a new hidden one, not to the one shown.
#[test]
fn moving_to_a_special_workspace_finds_the_one_of_that_name() {
    let mut m = Model::new();
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.ok(|l| l.toggle_special(OWNER, "a"));
    assert_eq!(m.layout.shown_special(SIDE).unwrap().as_deref(), Some("a"));
    m.ok(|l| l.focus_output(OWNER, MAIN));
    m.open(1);
    m.ok(|l| l.move_to_special(OWNER, "b"));
    let info = m.info(1);
    assert_eq!((info.special, info.workspace.as_deref()), (true, Some("b")));
    assert_eq!(info.output, None, "it is hidden");

    m.open(2);
    m.ok(|l| l.move_to_special(OWNER, "a"));
    let info = m.info(2);
    assert_eq!((info.special, info.workspace.as_deref()), (true, Some("a")));
    assert_eq!(info.output, Some(SIDE), "it is shown on the other output");
}

/// A window on a special workspace left hidden when the seat's last output goes cannot be given the
/// focus: there is no output to show it on.
#[test]
fn a_window_on_a_hidden_special_workspace_cannot_be_focused_without_an_output() {
    let mut m = Model::new();
    m.open(1);
    m.ok(|l| l.move_to_special(OWNER, "scratch"));
    assert_eq!(m.info(1).output, None);
    m.ok(|l| l.remove_output(MAIN));
    m.refused(LayoutError::WorkspaceWithoutOutput, |l| {
        l.focus_window(w(1))
    });
}

/// The outputs a mode change moves are those whose left edge lies right of the changed output's:
/// `SIDE` (at 1920) changing mode moves `THIRD` (at 3840) and leaves `MAIN` (at 0) and an output
/// stacked below it, at the same left edge, where they are. This is Yuna's rule, documented on
/// `Layout::configure_output`.
#[test]
fn a_mode_change_moves_only_the_outputs_right_of_the_changed_one() {
    let mut m = three_outputs();
    let below = OutputId(4);
    m.ok(|l| {
        l.add_output(
            OWNER,
            below,
            OutputConfig {
                position: Point {
                    x: 1920.0,
                    y: 1080.0,
                },
                physical_width: 1920,
                physical_height: 1080,
                scale: yuna_types::Scale::ONE,
            },
        )
    });
    m.ok(|l| l.configure_output(SIDE, 2560, 1440, scale(1.0)));
    assert_eq!(m.layout.output_rect(SIDE).unwrap().right(), 4480.0);
    assert_eq!(m.layout.output_rect(THIRD).unwrap().x, 4480.0);
    assert_eq!(m.layout.output_rect(MAIN).unwrap().x, 0.0);
    assert_eq!(m.layout.output_rect(below).unwrap().x, 1920.0);
}

/// ADR-0183: a window moved to another output lands on the workspace that output shows, at the
/// end of its strip, focused, and the seat follows it there; the output it left keeps its other
/// windows.
#[test]
fn a_window_moved_to_an_output_lands_on_the_workspace_it_shows() {
    let mut m = three_outputs();
    m.open(1);
    m.open(2);
    let (_, side_shown) = m.workspaces(SIDE);
    let side_workspace = m.workspace_id(SIDE, side_shown);
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    assert_eq!(m.info(2).output, Some(SIDE));
    assert_eq!(m.placement(2).workspace, side_workspace);
    assert!(m.placement(2).tiled);
    assert_eq!(m.layout.active_output(OWNER), Some(SIDE));
    assert_eq!(m.focused(), Some(2));
    assert_eq!((m.shown(MAIN), m.shown(SIDE)), (vec![1], vec![2]));
}

/// A window moved to the output it is on stays where it is: nothing changes.
#[test]
fn a_window_moved_to_its_own_output_stays() {
    let mut m = three_outputs();
    m.open(1);
    m.open(2);
    let before = format!("{:?}", m.layout);
    m.ok(|l| l.move_to_output(OWNER, MAIN));
    assert_eq!(before, format!("{:?}", m.layout));
}

/// A floating window keeps its layer and its place from the working area's corner, on the output
/// it moves to.
#[test]
fn a_floating_window_moved_to_an_output_keeps_its_place_there() {
    let mut m = three_outputs();
    let floating = OpenOptions {
        floating: true,
        committed: Some(Size { w: 400.0, h: 300.0 }),
        ..OpenOptions::default()
    };
    m.open_with(OWNER, 1, floating);
    assert_rect(m.rect(1), rect(760.0, 390.0, 400.0, 300.0));
    m.ok(|l| l.move_to_output(OWNER, THIRD));
    assert!(m.info(1).floating);
    assert_rect(m.rect(1), rect(3840.0 + 760.0, 390.0, 400.0, 300.0));
}

/// A special workspace shown over the output a window moves to is hidden, so that the window is
/// seen; a window on the special workspace shown over the output it is moved to stays there.
#[test]
fn moving_to_an_output_hides_its_special_workspace_but_for_a_window_on_it() {
    let mut m = three_outputs();
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.ok(|l| l.toggle_special(OWNER, "scratch"));
    m.open(1);
    assert!(m.info(1).special);
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    let info = m.info(1);
    assert_eq!((info.special, info.output), (true, Some(SIDE)), "it stays");

    m.ok(|l| l.focus_output(OWNER, MAIN));
    m.open(2);
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    assert_eq!(m.layout.shown_special(SIDE).unwrap(), None);
    let info = m.info(2);
    assert_eq!((info.special, info.output), (false, Some(SIDE)));
    assert_eq!(m.focused(), Some(2));
}

/// With no window focused, a move to an output does nothing; an unknown output and another
/// seat's are refused, nothing changed.
#[test]
fn moving_to_an_output_needs_a_focused_window_and_an_output_of_the_seat() {
    let mut m = three_outputs();
    let before = format!("{:?}", m.layout);
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    assert_eq!(before, format!("{:?}", m.layout));

    m.open(1);
    let agents = OutputId(4);
    m.ok(|l| l.add_seat(AGENT));
    m.ok(|l| l.add_output(AGENT, agents, output(5760.0, 1920, 1080, 1.0)));
    m.refused(LayoutError::OutputOfAnotherSeat, |l| {
        l.move_to_output(OWNER, agents)
    });
    m.refused(LayoutError::UnknownOutput(OutputId(9)), |l| {
        l.move_to_output(OWNER, OutputId(9))
    });
    assert_eq!(m.info(1).output, Some(MAIN));
}

/// A pinned window moved to another output is unpinned there, as every move to another
/// workspace unpins one; moved to the output it is pinned on, it stays, pinned.
#[test]
fn a_pinned_window_moved_to_another_output_is_unpinned() {
    let mut m = three_outputs();
    let floating = OpenOptions {
        floating: true,
        ..OpenOptions::default()
    };
    m.open_with(OWNER, 1, floating);
    m.ok(|l| l.set_pinned(w(1), true));
    m.ok(|l| l.move_to_output(OWNER, MAIN));
    assert!(m.info(1).pinned, "on its own output, it stays pinned");
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    let info = m.info(1);
    assert_eq!(
        (info.output, info.floating, info.pinned),
        (Some(SIDE), true, false)
    );
    assert_eq!(m.focused(), Some(1));
}

/// A dialog moved to another output goes alone, as a move to a workspace moves it: its parent
/// stays where it is.
#[test]
fn a_dialog_moved_to_another_output_leaves_its_parent() {
    let mut m = three_outputs();
    m.open(1);
    let dialog = OpenOptions {
        parent: Some(w(1)),
        ..OpenOptions::default()
    };
    m.open_with(OWNER, 2, dialog);
    assert_eq!(m.focused(), Some(2));
    m.ok(|l| l.move_to_output(OWNER, SIDE));
    let moved = m.info(2);
    assert_eq!((moved.output, moved.floating), (Some(SIDE), true));
    assert_eq!(m.info(1).output, Some(MAIN));
    assert_eq!(m.shown(MAIN), vec![1]);
    assert_eq!(m.focused(), Some(2));
}
