//! Floating windows (niri).

use crate::harness::*;
use yuna_layout::{LayoutError, OpenOptions, Options};
use yuna_types::{Direction, Size};

fn floating(size: Option<Size>) -> OpenOptions {
    OpenOptions {
        floating: true,
        size,
        ..OpenOptions::default()
    }
}

/// niri: docs/wiki/Floating-Windows.md:5-7.
#[test]
fn floating_windows_open_centred_over_the_tiles_and_do_not_scroll() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(OWNER, 2, floating(Some(Size { w: 640.0, h: 480.0 })));
    assert_rect(m.rect(2), rect(640.0, 300.0, 640.0, 480.0));
    assert_eq!(
        m.shown(MAIN),
        vec![1, 2],
        "floating windows are drawn over the tiled ones"
    );
    assert!(!m.placement(2).tiled);
    // Tiled windows opening and scrolling move the strip, not the floating window.
    m.ok(|l| l.switch_focus_floating(OWNER));
    m.open(3);
    m.open(4);
    assert_rect(m.rect(2), rect(640.0, 300.0, 640.0, 480.0));
}

/// niri: docs/wiki/Floating-Windows.md:10-14.
#[test]
fn a_window_floats_and_tiles_back_and_floats_again_where_it_was() {
    let mut m = Model::new();
    m.open(1);
    m.open(2);
    m.ok(|l| l.set_floating(w(2), true));
    // Centred, at its tiled size.
    assert_rect(m.rect(2), rect((1920.0 - 936.0) / 2.0, 16.0, 936.0, 1048.0));
    assert_eq!(m.focused(), Some(2));
    m.ok(|l| l.set_floating_rect(w(2), rect(10.0, 20.0, 300.0, 200.0)));
    m.ok(|l| l.set_floating(w(2), false));
    assert!(m.placement(2).tiled);
    assert_eq!(m.focused(), Some(2));
    m.ok(|l| l.set_floating(w(2), true));
    assert_rect(m.rect(2), rect(10.0, 20.0, 300.0, 200.0));
}

/// niri: docs/wiki/Floating-Windows.md:10-14.
#[test]
fn focus_switches_between_floating_and_tiled_windows() {
    let mut m = Model::new();
    m.open(1);
    m.open_with(OWNER, 2, floating(None));
    assert_eq!(m.focused(), Some(2));
    m.ok(|l| l.switch_focus_floating(OWNER));
    assert_eq!(m.focused(), Some(1));
    m.ok(|l| l.switch_focus_floating(OWNER));
    assert_eq!(m.focused(), Some(2));
    // The last floating window closing gives the focus back to the tiles.
    m.ok(|l| l.close_window(w(2)));
    assert_eq!(m.focused(), Some(1));
}

/// niri: src/layout/floating.rs:136-159 ("Numbers taken from Mutter").
#[test]
fn a_floating_window_may_hang_off_the_edge_but_stays_within_reach() {
    let mut m = Model::new();
    m.open_with(OWNER, 1, floating(None));
    // Partly off the right edge: allowed, as in niri.
    m.ok(|l| l.set_floating_rect(w(1), rect(1800.0, 100.0, 400.0, 300.0)));
    assert_rect(m.rect(1), rect(1800.0, 100.0, 400.0, 300.0));
    // Almost wholly off: a quarter of it, at most 75 units, stays on the working area.
    m.ok(|l| l.set_floating_rect(w(1), rect(5000.0, -5000.0, 400.0, 300.0)));
    assert_rect(
        m.rect(1),
        rect(1920.0 - 75.0, -(300.0 - 75.0), 400.0, 300.0),
    );
    // A window larger than the output keeps its size.
    m.ok(|l| l.set_floating_rect(w(1), rect(0.0, 0.0, 5000.0, 3000.0)));
    assert_eq!((m.rect(1).w, m.rect(1).h), (5000.0, 3000.0));
}

/// niri: docs/wiki/Floating-Windows.md:12-14.
#[test]
fn directional_focus_among_floating_windows_follows_their_places() {
    let mut m = Model::new();
    for (n, x) in [(1, 0.0), (2, 600.0), (3, 1200.0)] {
        m.open_with(OWNER, n, floating(None));
        m.ok(|l| l.set_floating_rect(w(n), rect(x, 100.0, 500.0, 400.0)));
    }
    assert_eq!(m.focused(), Some(3));
    m.ok(|l| l.focus(OWNER, Direction::Left));
    assert_eq!(m.focused(), Some(2));
    m.ok(|l| l.focus(OWNER, Direction::Left));
    assert_eq!(m.focused(), Some(1));
    // Focusing raises: window 1 is now drawn last.
    assert_eq!(m.shown(MAIN).last(), Some(&1));
}

/// niri: src/layout/floating.rs:412-418 (a window leaving the tiles takes its own size).
#[test]
fn a_fullscreen_window_floated_takes_its_tiled_size_not_the_outputs() {
    let mut m = Model::new();
    m.open(1);
    m.ok(|l| l.set_fullscreen(w(1), true));
    m.ok(|l| l.set_floating(w(1), true));
    assert!(!m.info(1).fullscreen);
    assert_eq!((m.rect(1).w, m.rect(1).h), (936.0, 1048.0));
}

/// niri: src/utils/mod.rs:525-535 (a window larger than the area shows from its top-left).
#[test]
fn a_new_floating_window_larger_than_the_output_opens_from_its_top_left_corner() {
    let mut m = Model::new();
    m.open_with(
        OWNER,
        1,
        floating(Some(Size {
            w: 3000.0,
            h: 2000.0,
        })),
    );
    assert_rect(m.rect(1), rect(0.0, 0.0, 3000.0, 2000.0));
}

/// niri: src/layout/workspace.rs:611; the size asked when it opened is kept.
#[test]
fn a_window_opened_floating_and_fullscreen_floats_back_at_the_size_it_asked() {
    let mut m = Model::new();
    m.open_with(
        OWNER,
        1,
        OpenOptions {
            floating: true,
            fullscreen: true,
            size: Some(Size { w: 640.0, h: 480.0 }),
            ..OpenOptions::default()
        },
    );
    m.ok(|l| l.set_fullscreen(w(1), false));
    assert_rect(m.rect(1), rect(640.0, 300.0, 640.0, 480.0));
}

/// niri: src/layout/floating.rs:431-449, a floating window is asked 0 × 0 and takes the size its
/// client commits, keeping its top-left corner. Yuna's rule (ADR-0026): a resize by the
/// compositor is asked of the client, which is drawn at what it commits, as niri draws a tile.
#[test]
fn a_floating_window_follows_its_commits_until_the_compositor_resizes_it() {
    let mut m = Model::new();
    m.open_with(OWNER, 1, floating(None));
    assert_eq!(m.placement(1).configure, Size::default());
    // Opened centred at the default 800 × 600.
    m.ok(|l| l.commit_size(w(1), Size { w: 500.0, h: 400.0 }));
    assert_rect(m.rect(1), rect(560.0, 240.0, 500.0, 400.0));
    m.ok(|l| l.set_floating_rect(w(1), rect(100.0, 50.0, 500.0, 400.0)));
    m.ok(|l| l.commit_size(w(1), Size { w: 600.0, h: 450.0 }));
    assert_rect(m.rect(1), rect(100.0, 50.0, 600.0, 450.0));
    m.ok(|l| l.set_floating_rect(w(1), rect(100.0, 50.0, 640.0, 480.0)));
    assert_eq!(m.placement(1).configure, Size { w: 640.0, h: 480.0 });
    m.ok(|l| l.commit_size(w(1), Size { w: 700.0, h: 500.0 }));
    assert_rect(m.rect(1), rect(100.0, 50.0, 700.0, 500.0));
    assert_eq!(m.placement(1).configure, Size { w: 640.0, h: 480.0 });
}

/// Yuna's rule (ADR-0026): a rule's size is asked of a floating window and kept asked, whatever
/// its client commits; the window is drawn at what it commits (niri: src/layout/tile.rs).
#[test]
fn a_floating_window_sized_by_a_rule_is_asked_that_size_and_keeps_it() {
    let mut m = Model::new();
    m.open_with(OWNER, 1, floating(Some(Size { w: 640.0, h: 480.0 })));
    assert_eq!(m.placement(1).configure, Size { w: 640.0, h: 480.0 });
    m.ok(|l| l.commit_size(w(1), Size { w: 300.0, h: 200.0 }));
    assert_rect(m.rect(1), rect(640.0, 300.0, 300.0, 200.0));
    assert_eq!(m.placement(1).configure, Size { w: 640.0, h: 480.0 });
}

/// The checker's case: a rule's size given to a window that opens tiled is not a floating size;
/// floated later, it keeps following its client's commits.
#[test]
fn a_rule_size_on_a_tiled_window_does_not_pin_it_when_it_floats() {
    let mut m = Model::new();
    let sized = yuna_layout::OpenOptions {
        size: Some(Size { w: 640.0, h: 480.0 }),
        ..yuna_layout::OpenOptions::default()
    };
    m.open_with(OWNER, 1, sized);
    assert!(m.placement(1).tiled);
    m.ok(|l| l.set_floating(w(1), true));
    m.ok(|l| l.commit_size(w(1), Size { w: 300.0, h: 200.0 }));
    assert_eq!(m.rect(1).w, 300.0);
    assert_eq!(m.rect(1).h, 200.0);
}

/// A floating window at 320 × 240, its corner at (560, 240), the corner the default 800 × 600
/// opened it at: as a `--floating` seat's window is once its client committed its size.
fn floating_at_320_by_240() -> Model {
    let mut m = Model::new();
    m.open_with(OWNER, 1, floating(None));
    m.ok(|l| l.commit_size(w(1), Size { w: 320.0, h: 240.0 }));
    assert_rect(m.rect(1), rect(560.0, 240.0, 320.0, 240.0));
    assert_eq!(m.placement(1).configure, Size::default());
    m
}

/// ADR-0183: a size a command gives a floating window is asked of its client, its corner kept,
/// until the commit that answers it; then the window is asked 0 × 0 again and follows its
/// client's commits, as ADR-0169's floating window does.
#[test]
fn a_size_given_to_a_floating_window_is_asked_once_then_it_follows_its_commits() {
    let mut m = floating_at_320_by_240();
    let asked = Size { w: 640.0, h: 480.0 };
    m.ok(|l| l.set_floating_size(w(1), asked));
    assert_eq!(m.placement(1).configure, asked);
    // Placed at the size asked from its corner until its client answers.
    assert!(m.layout.awaits_commit(w(1)));
    assert_rect(m.rect(1), rect(560.0, 240.0, 640.0, 480.0));
    assert!(m.info(1).floating);

    // The answer ends the ask.
    m.ok(|l| l.commit_size(w(1), asked));
    assert!(!m.layout.awaits_commit(w(1)));
    assert_eq!(m.placement(1).configure, Size::default());
    assert_rect(m.rect(1), rect(560.0, 240.0, 640.0, 480.0));

    // A size its client chooses afterwards is the window's, its corner kept.
    m.ok(|l| l.commit_size(w(1), Size { w: 500.0, h: 400.0 }));
    assert_rect(m.rect(1), rect(560.0, 240.0, 500.0, 400.0));
    assert_eq!(m.placement(1).configure, Size::default());
}

/// A client that answers the size asked with its own ends the ask as well: the window takes its
/// size and chooses it from then on, never asked the size again.
#[test]
fn a_client_answering_with_its_own_size_ends_the_ask() {
    let mut m = floating_at_320_by_240();
    m.ok(|l| l.set_floating_size(w(1), Size { w: 640.0, h: 480.0 }));
    m.ok(|l| l.commit_size(w(1), Size { w: 320.0, h: 240.0 }));
    assert_rect(m.rect(1), rect(560.0, 240.0, 320.0, 240.0));
    assert_eq!(m.placement(1).configure, Size::default());
}

/// Unlike a resize that keeps the size, a size given by a command frees the window from a
/// rule's size and from an earlier resize: once its client answers, it follows its commits.
#[test]
fn a_size_given_frees_a_window_from_a_rules_size_or_a_resize() {
    let mut m = Model::new();
    m.open_with(OWNER, 1, floating(Some(Size { w: 640.0, h: 480.0 })));
    m.open_with(OWNER, 2, floating(None));
    m.ok(|l| l.set_floating_rect(w(2), rect(100.0, 50.0, 640.0, 480.0)));
    for n in [1, 2] {
        let corner = m.rect(n);
        let asked = Size { w: 300.0, h: 200.0 };
        m.ok(|l| l.set_floating_size(w(n), asked));
        assert_eq!(m.placement(n).configure, asked);
        m.ok(|l| l.commit_size(w(n), asked));
        assert_eq!(m.placement(n).configure, Size::default());
        m.ok(|l| l.commit_size(w(n), Size { w: 500.0, h: 400.0 }));
        assert_rect(m.rect(n), rect(corner.x, corner.y, 500.0, 400.0));
    }
}

/// A floating window may be given a size larger than its output, up to the layout's bound,
/// 100,000 on a side, from its corner.
#[test]
fn a_size_larger_than_the_output_is_given_up_to_the_bound() {
    let mut m = floating_at_320_by_240();
    m.ok(|l| {
        l.set_floating_size(
            w(1),
            Size {
                w: 8_692.0,
                h: 64.0,
            },
        )
    });
    assert_rect(m.rect(1), rect(560.0, 240.0, 8_692.0, 64.0));
    assert_eq!(
        m.placement(1).configure,
        Size {
            w: 8_692.0,
            h: 64.0
        }
    );
    let bound = Size {
        w: yuna_layout::MAX_SIZE,
        h: yuna_layout::MAX_SIZE,
    };
    m.ok(|l| l.set_floating_size(w(1), bound));
    assert_eq!(m.placement(1).configure, bound);
}

/// A window minimised before it answers is asked the size again when it comes back, in its place.
#[test]
fn a_window_minimised_before_it_answers_is_asked_again_when_it_comes_back() {
    let mut m = floating_at_320_by_240();
    let asked = Size { w: 640.0, h: 480.0 };
    m.ok(|l| l.set_floating_size(w(1), asked));
    m.ok(|l| l.minimise(w(1)));
    m.ok(|l| l.focus_window(w(1)));
    assert_eq!(m.placement(1).configure, asked);
    assert_rect(m.rect(1), rect(560.0, 240.0, 640.0, 480.0));
}

/// A size is given to a floating window alone, not minimised; a size of 0, negative, not finite
/// or above the bound is refused; each refusal changes nothing.
#[test]
fn a_size_is_refused_for_a_tiled_or_minimised_window_and_for_nonsense() {
    let mut m = floating_at_320_by_240();
    let size = Size { w: 640.0, h: 480.0 };
    m.open(2);
    m.refused(LayoutError::WindowTiled, |l| {
        l.set_floating_size(w(2), size)
    });
    m.ok(|l| l.set_fullscreen(w(2), true));
    m.refused(LayoutError::WindowTiled, |l| {
        l.set_floating_size(w(2), size)
    });
    m.refused(LayoutError::UnknownWindow(w(9)), |l| {
        l.set_floating_size(w(9), size)
    });
    let above = yuna_layout::MAX_SIZE + 1.0;
    for nonsense in [
        Size { w: 0.0, h: 480.0 },
        Size { w: 640.0, h: 0.0 },
        Size { w: -1.0, h: 480.0 },
        Size {
            w: f64::NAN,
            h: 480.0,
        },
        Size {
            w: 640.0,
            h: f64::INFINITY,
        },
        Size { w: above, h: 480.0 },
        Size { w: 640.0, h: above },
    ] {
        m.refused(LayoutError::InvalidValue, |l| {
            l.set_floating_size(w(1), nonsense)
        });
    }
    m.ok(|l| l.minimise(w(1)));
    m.refused(LayoutError::WindowMinimised, |l| {
        l.set_floating_size(w(1), size)
    });
}

/// On an output at scale 1.5, the size asked is the size given, whole, though the window's
/// rectangle lies on the output's pixel grid.
#[test]
fn the_size_asked_is_the_size_given_on_a_fractional_scale() {
    let mut m = Model::bare(Options::default());
    m.ok(|l| l.add_seat(OWNER));
    m.ok(|l| l.add_output(OWNER, MAIN, output(0.0, 2880, 1620, 1.5)));
    m.open_with(OWNER, 1, floating(None));
    let asked = Size { w: 641.0, h: 479.0 };
    m.ok(|l| l.set_floating_size(w(1), asked));
    assert_eq!(m.placement(1).configure, asked);
}

/// A size given is kept within the minimum and maximum the window's client set, on each axis
/// where it set one, its corner kept; a window of a fixed size is asked that size, whatever it
/// is given.
#[test]
fn a_size_given_is_kept_within_the_windows_limits() {
    let mut m = Model::new();
    let limited = OpenOptions {
        min_size: Size { w: 200.0, h: 0.0 },
        max_size: Size { w: 800.0, h: 600.0 },
        committed: Some(Size { w: 400.0, h: 300.0 }),
        ..floating(None)
    };
    m.open_with(OWNER, 1, limited);
    let corner = m.rect(1);
    m.ok(|l| {
        l.set_floating_size(
            w(1),
            Size {
                w: 1000.0,
                h: 100.0,
            },
        )
    });
    assert_eq!(m.placement(1).configure, Size { w: 800.0, h: 100.0 });
    assert_rect(m.rect(1), rect(corner.x, corner.y, 800.0, 100.0));
    m.ok(|l| l.set_floating_size(w(1), Size { w: 50.0, h: 5000.0 }));
    assert_eq!(m.placement(1).configure, Size { w: 200.0, h: 600.0 });
    assert_rect(m.rect(1), rect(corner.x, corner.y, 200.0, 600.0));

    let fixed = Size { w: 640.0, h: 480.0 };
    let fixed_size = OpenOptions {
        min_size: fixed,
        max_size: fixed,
        committed: Some(fixed),
        ..floating(None)
    };
    m.open_with(OWNER, 2, fixed_size);
    assert_eq!(m.placement(2).configure, fixed);
    m.ok(|l| l.set_floating_size(w(2), Size { w: 800.0, h: 600.0 }));
    assert_eq!(m.placement(2).configure, fixed);
    assert!(m.layout.awaits_commit(w(2)));
    m.ok(|l| l.commit_size(w(2), fixed));
    assert!(!m.layout.awaits_commit(w(2)));
    assert_eq!(m.placement(2).configure, fixed);
}

/// A window tiled before it answers a size given is asked its tile's size, and the ask ends
/// unanswered: floated again, it chooses its own size, never asked the old one.
#[test]
fn tiling_a_window_before_it_answers_ends_the_ask() {
    let mut m = floating_at_320_by_240();
    let asked = Size { w: 640.0, h: 480.0 };
    m.ok(|l| l.set_floating_size(w(1), asked));
    m.ok(|l| l.set_floating(w(1), false));
    assert!(m.placement(1).tiled);
    assert_ne!(m.placement(1).configure, asked);
    m.ok(|l| l.set_floating(w(1), true));
    assert!(m.info(1).floating);
    assert_eq!(
        m.placement(1).configure,
        Size::default(),
        "it chooses its own size again"
    );
}

/// A window made fullscreen before it answers a size given is asked its output's size, and the
/// ask ends unanswered: back from fullscreen, it floats again and chooses its own size.
#[test]
fn a_window_made_fullscreen_before_it_answers_ends_the_ask() {
    let mut m = floating_at_320_by_240();
    m.ok(|l| l.set_floating_size(w(1), Size { w: 640.0, h: 480.0 }));
    m.ok(|l| l.set_fullscreen(w(1), true));
    assert!(m.placement(1).fullscreen);
    assert_eq!(
        m.placement(1).configure,
        Size {
            w: 1920.0,
            h: 1080.0
        }
    );
    m.ok(|l| l.set_fullscreen(w(1), false));
    assert!(m.info(1).floating, "it floats back");
    assert_eq!(m.placement(1).configure, Size::default());
}
