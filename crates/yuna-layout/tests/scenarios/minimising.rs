//! Minimising, Yuna's own
//! ([ADR-0168](../../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)):
//! a window minimised leaves the layout as it would close, its workspace keeps it with its place,
//! and focusing it puts it back there.

use crate::harness::*;
use yuna_layout::{ColumnWidth, LayoutError, OpenOptions, Options};
use yuna_types::{Direction, Size, Tiling};

/// The windows of `MAIN`'s shown workspace, as its list gives them: the tiled ones in reading
/// order, the floating ones, then the minimised ones.
fn listed(m: &Model) -> Vec<u64> {
    let workspaces = m.layout.workspaces(MAIN).unwrap();
    let shown = workspaces.iter().find(|w| w.shown).unwrap();
    shown.windows.iter().map(|w| w.0).collect()
}

fn floating(size: Size) -> OpenOptions {
    OpenOptions {
        floating: true,
        size: Some(size),
        ..OpenOptions::default()
    }
}

#[test]
fn a_minimised_window_leaves_the_layout_and_the_focus_goes_to_its_neighbour() {
    let mut m = Model::new();
    for n in 1..=3 {
        m.open(n);
    }
    m.ok(|l| l.focus_window(w(2)));
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(m.shown(MAIN), vec![1, 3], "it is drawn nowhere");
    assert_eq!(m.focused(), Some(3), "as when it closes");
    let info = m.info(2);
    assert!(info.minimised);
    assert_eq!(info.output, Some(MAIN), "its workspace keeps it");
    assert!(m.layout.is_minimised(w(2)));
    assert!(!m.layout.is_minimised(w(3)));
    assert_eq!(listed(&m), vec![1, 3, 2]);
    // Minimising it again changes nothing.
    let before = format!("{:?}", m.layout);
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(before, format!("{:?}", m.layout));
}

#[test]
fn a_minimised_window_comes_back_in_its_column_s_place_focused() {
    let mut m = Model::new();
    for n in 1..=3 {
        m.open(n);
    }
    m.ok(|l| l.change_width(w(2), -0.25));
    let width = m.rect(2).w;
    m.ok(|l| l.minimise(w(2)));
    m.ok(|l| l.focus_window(w(1)));
    m.ok(|l| l.focus_window(w(2)));
    assert!(!m.info(2).minimised);
    assert_eq!(listed(&m), vec![1, 2, 3], "between its neighbours again");
    assert_eq!(m.focused(), Some(2));
    assert_eq!(m.rect(2).w, width, "at its column's width");
    assert_eq!(m.placement(2).configure.w, width);
}

#[test]
fn a_window_comes_back_at_its_column_s_index_clamped_to_the_columns_left() {
    let mut m = Model::new();
    for n in 1..=4 {
        m.open(n);
    }
    m.ok(|l| l.minimise(w(4)));
    m.ok(|l| l.close_window(w(3)));
    m.ok(|l| l.close_window(w(2)));
    m.ok(|l| l.focus_window(w(4)));
    assert_eq!(listed(&m), vec![1, 4], "last, where it was");
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.open_window(OWNER, w(5), OpenOptions::default()));
    m.ok(|l| l.focus_window(w(1)));
    assert_eq!(listed(&m), vec![1, 4, 5], "first, where it was");
}

#[test]
fn a_window_sharing_a_column_comes_back_into_it_at_its_place() {
    let mut m = Model::new();
    for n in 1..=3 {
        m.open(n);
    }
    // Window 3 joins window 2's column, below it.
    m.ok(|l| l.consume_or_expel(OWNER, Direction::Left));
    let column = m.placement(2).column;
    assert_eq!(m.placement(3).column, column);
    m.ok(|l| l.focus_window(w(2)));
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(
        m.placement(3).column,
        column,
        "the column stays with window 3"
    );
    m.ok(|l| l.focus_window(w(2)));
    assert_eq!(m.placement(2).column, column, "back in its column");
    assert_eq!(listed(&m), vec![1, 2, 3], "above window 3 again");
    assert!(m.rect(2).y < m.rect(3).y);
}

#[test]
fn a_floating_window_comes_back_at_its_rectangle_and_a_pinned_one_pinned() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(OWNER, 2, floating(Size { w: 400.0, h: 300.0 }));
    m.ok(|l| l.set_floating_rect(w(2), rect(100.0, 200.0, 400.0, 300.0)));
    let drawn = m.rect(2);
    m.ok(|l| l.set_pinned(w(2), true));
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(m.focused(), Some(1));
    let info = m.info(2);
    assert!(info.minimised && info.floating && info.pinned);
    // Another workspace is shown meanwhile; the window comes back to its own.
    m.ok(|l| l.focus_workspace(OWNER, "web"));
    m.ok(|l| l.focus_window(w(2)));
    assert_eq!(m.workspaces(MAIN).1, 0, "its workspace is shown again");
    assert_eq!(m.focused(), Some(2));
    assert_rect(m.rect(2), drawn);
    assert!(m.info(2).pinned);
    assert!(!m.placement(2).tiled);
}

#[test]
fn a_floating_window_comes_back_at_the_size_its_client_last_committed() {
    let mut m = Model::new();
    m.open_with(
        OWNER,
        1,
        OpenOptions {
            floating: true,
            committed: Some(Size { w: 400.0, h: 300.0 }),
            ..OpenOptions::default()
        },
    );
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.commit_size(w(1), Size { w: 500.0, h: 200.0 }));
    m.ok(|l| l.focus_window(w(1)));
    let drawn = m.rect(1);
    assert_eq!((drawn.w, drawn.h), (500.0, 200.0));
}

#[test]
fn a_fullscreen_game_minimised_comes_back_fullscreen() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.set_fullscreen(w(2), true));
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(m.shown(MAIN), vec![1]);
    let info = m.info(2);
    assert!(info.minimised && info.fullscreen);
    m.ok(|l| l.focus_window(w(2)));
    let placed = m.placement(2);
    assert!(placed.fullscreen);
    assert_rect(placed.rect, rect(0.0, 0.0, 1920.0, 1080.0));
    // It left fullscreen where it was: one column right of window 1's.
    m.ok(|l| l.set_fullscreen(w(2), false));
    assert_eq!(listed(&m), vec![1, 2]);
}

#[test]
fn a_window_opened_floating_then_fullscreen_floats_back_after_its_return() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(
        OWNER,
        2,
        OpenOptions {
            floating: true,
            fullscreen: true,
            ..OpenOptions::default()
        },
    );
    m.ok(|l| l.minimise(w(2)));
    m.ok(|l| l.focus_window(w(2)));
    m.ok(|l| l.set_fullscreen(w(2), false));
    assert!(m.info(2).floating, "its promise to float back is kept");
}

#[test]
fn a_dialog_minimised_over_its_fullscreen_game_gives_the_focus_back_to_the_game() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.set_fullscreen(w(2), true));
    m.open_with(
        OWNER,
        3,
        OpenOptions {
            parent: Some(w(2)),
            ..OpenOptions::default()
        },
    );
    assert_eq!(m.focused(), Some(3));
    m.ok(|l| l.minimise(w(3)));
    assert_eq!(m.focused(), Some(2));
}

#[test]
fn a_window_minimised_in_dwindle_comes_back_where_a_new_window_goes() {
    let mut m = Model::with(Options {
        default_tiling: Tiling::Dwindle,
        ..Options::default()
    });
    for n in 1..=3 {
        m.open(n);
    }
    m.ok(|l| l.set_full_width(w(3), true));
    m.ok(|l| l.minimise(w(3)));
    assert!(m.info(3).full_width, "maximised, it comes back maximised");
    m.ok(|l| l.focus_window(w(1)));
    m.ok(|l| l.focus_window(w(3)));
    assert_eq!(m.focused(), Some(3));
    assert!(m.info(3).full_width);
    assert_rect(m.rect(3), rect(16.0, 16.0, 1888.0, 1048.0));
}

#[test]
fn a_window_comes_back_into_the_tiling_its_workspace_has_now() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.set_tiling(OWNER, Tiling::Dwindle));
    m.ok(|l| l.focus_window(w(1)));
    assert!(m.placement(1).tiled);
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.set_tiling(OWNER, Tiling::Scrolling));
    m.ok(|l| l.focus_window(w(1)));
    assert_eq!(
        listed(&m),
        vec![2, 1],
        "in a new column, where a new window goes"
    );
    assert_eq!(
        m.layout.window(w(1)).map(|info| info.full_width),
        Some(false)
    );
}

#[test]
fn an_unnamed_workspace_holding_a_minimised_window_stays_until_the_window_closes() {
    let mut m = Model::new();
    m.open(1);
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.focus_workspace(OWNER, "web"));
    assert_eq!(
        m.workspaces(MAIN),
        (vec!["-".to_owned(), "web".to_owned()], 1)
    );
    m.ok(|l| l.close_window(w(1)));
    assert_eq!(m.workspaces(MAIN), (vec!["web".to_owned()], 0));
}

#[test]
fn a_named_workspace_holding_a_minimised_window_is_not_empty() {
    let mut m = Model::new();
    m.ok(|l| l.add_workspace(OWNER, "web", None));
    m.ok(|l| l.focus_workspace(OWNER, "web"));
    m.open(1);
    m.ok(|l| l.minimise(w(1)));
    assert_eq!(
        m.layout.named_workspace_windows(OWNER, "web"),
        vec![w(1)],
        "its list names the minimised window"
    );
}

#[test]
fn a_special_workspace_whose_last_shown_window_is_minimised_hides_and_comes_back_with_it() {
    let mut m = Model::new();
    m.open(1);
    m.ok(|l| l.toggle_special(OWNER, "scratch"));
    m.open(2);
    m.ok(|l| l.minimise(w(2)));
    assert_eq!(m.layout.shown_special(MAIN).unwrap(), None);
    assert_eq!(m.focused(), Some(1));
    let info = m.info(2);
    assert!(info.special && info.minimised && info.output.is_none());
    m.ok(|l| l.focus_window(w(2)));
    assert_eq!(
        m.layout.shown_special(MAIN).unwrap().as_deref(),
        Some("scratch")
    );
    assert_eq!(m.focused(), Some(2));
}

#[test]
fn a_window_minimised_on_a_seat_without_an_output_stays_minimised_when_focused() {
    let mut m = Model::new();
    m.ok(|l| l.add_seat(AGENT));
    m.open_with(AGENT, 1, OpenOptions::default());
    m.ok(|l| l.minimise(w(1)));
    m.refused(LayoutError::WorkspaceWithoutOutput, |l| {
        l.focus_window(w(1))
    });
    assert!(m.info(1).minimised);
    // An output comes: the window comes back when it is focused.
    m.ok(|l| l.add_output(AGENT, SIDE, output(1920.0, 1920, 1080, 1.0)));
    assert!(m.info(1).minimised, "an output alone brings nothing back");
    m.ok(|l| l.focus_window(w(1)));
    assert_eq!(m.shown(SIDE), vec![1]);
}

#[test]
fn a_minimised_window_moves_with_its_workspace_when_its_output_goes() {
    let mut m = Model::new();
    m.ok(|l| l.add_output(OWNER, SIDE, output(1920.0, 1920, 1080, 1.0)));
    m.ok(|l| l.focus_output(OWNER, SIDE));
    m.open(1);
    m.open(2);
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.remove_output(SIDE));
    assert_eq!(m.info(1).output, Some(MAIN));
    m.ok(|l| l.focus_window(w(1)));
    assert_eq!(m.shown(MAIN), vec![1, 2]);
}

#[test]
fn a_request_to_activate_a_minimised_window_brings_it_back_unless_a_game_holds_the_screen() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.minimise(w(1)));
    assert_eq!(m.layout.request_activation(w(1)), Ok(true));
    m.check();
    assert_eq!(m.focused(), Some(1));
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.set_fullscreen(w(2), true));
    assert_eq!(m.layout.request_activation(w(1)), Ok(false));
    m.check();
    assert!(m.info(1).minimised, "the game keeps its screen");
}

#[test]
fn operations_that_place_a_minimised_window_are_refused() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(OWNER, 2, floating(Size { w: 400.0, h: 300.0 }));
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.minimise(w(2)));
    let minimised = LayoutError::WindowMinimised;
    m.refused(minimised.clone(), |l| l.set_fullscreen(w(1), true));
    m.refused(minimised.clone(), |l| l.set_fullscreen(w(1), false));
    m.refused(minimised.clone(), |l| l.set_fake_fullscreen(w(1), true));
    m.refused(minimised.clone(), |l| l.set_full_width(w(1), true));
    m.refused(minimised.clone(), |l| l.set_floating(w(1), true));
    m.refused(minimised.clone(), |l| l.cycle_preset_width(w(1), true));
    m.refused(minimised.clone(), |l| l.change_width(w(1), 0.1));
    m.refused(minimised.clone(), |l| l.set_pinned(w(2), true));
    m.refused(minimised, |l| {
        l.set_floating_rect(w(2), rect(0.0, 0.0, 100.0, 100.0))
    });
    // What a client says of its sizes is kept.
    m.ok(|l| l.set_size_limits(w(1), Size { w: 100.0, h: 0.0 }, Size::default()));
    m.ok(|l| l.commit_size(w(1), Size { w: 300.0, h: 300.0 }));
}

#[test]
fn a_minimised_window_closes_and_its_dialogs_stay() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(
        OWNER,
        2,
        OpenOptions {
            parent: Some(w(1)),
            ..OpenOptions::default()
        },
    );
    m.ok(|l| l.minimise(w(1)));
    assert_eq!(m.shown(MAIN), vec![2], "its dialog stays shown");
    m.ok(|l| l.close_window(w(1)));
    assert!(m.layout.window(w(1)).is_none());
    assert_eq!(m.shown(MAIN), vec![2]);
}

#[test]
fn a_dialog_of_a_minimised_window_opens_centred_without_the_focus() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.minimise(w(1)));
    m.open_with(
        OWNER,
        3,
        OpenOptions {
            parent: Some(w(1)),
            committed: Some(Size { w: 400.0, h: 300.0 }),
            ..OpenOptions::default()
        },
    );
    assert_eq!(m.focused(), Some(2));
    assert_rect(m.rect(3), rect(760.0, 390.0, 400.0, 300.0));
}

#[test]
fn a_full_width_window_comes_back_full_width_in_a_column_of_its_own() {
    let mut m = Model::with(Options {
        default_width: ColumnWidth::Proportion(0.5),
        ..Options::default()
    });
    m.open(1);
    m.open(2);
    m.ok(|l| l.set_full_width(w(2), true));
    m.ok(|l| l.minimise(w(2)));
    m.ok(|l| l.focus_window(w(2)));
    assert!(m.info(2).full_width, "its own column, full width again");
}
