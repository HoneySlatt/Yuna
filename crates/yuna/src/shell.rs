//! `xdg-shell` and `xdg-decoration` in front of the layout model
//! ([ADR-0024](../../../docs/adr/0024-no-title-bars.md),
//! [ADR-0111](../../../docs/adr/0111-the-layout-models-shape-plain-ids-a-branch-per-seat-asked-and-committed-sizes.md)), and the record of windows
//! both shells share, [`Toplevel`]: an `xdg_toplevel`, or an X11 window paired with its
//! Xwayland surface (`xwayland/windows.rs`).
//!
//! Every configure tells a window it is tiled on all four edges. Its decorations are on the
//! server's side, whatever mode its client asks, and Yuna draws none: no title bars.
//!
//! A toplevel's life: its initial commit gets a first configure with the size
//! [`Layout::size_on_open`](yuna_layout::Layout::size_on_open) foretells; its first buffer opens
//! it in the layout, with its parent, its limits and its window geometry; each later commit
//! passes on its limits and geometry when they change, and its geometry, changed or not, when it
//! answers the configure of a size its output's change of mode, or the command
//! `SetFloatingSize`, asked ([`Layout::awaits_commit`](yuna_layout::Layout::awaits_commit)); a
//! commit without a buffer, or the destruction of its toplevel or of its surface, closes it. Its
//! configures follow the layout's arrangement, at refresh boundaries (`frames.rs`). Fullscreen
//! and maximise requests always get a configure, as xdg-shell asks, even when the layout refuses
//! them or nothing changes. A window the layout refuses to open, or that would pass a cap on
//! windows ([`MAX_WINDOWS_PER_CLIENT`], [`MAX_WINDOWS`]), is not shown; its client gets frame
//! callbacks at the hidden windows' rate. A second `xdg_toplevel` on a surface whose first lives
//! ends its client with xdg-shell's `already_constructed`, which Smithay does not send; one on a
//! surface its client destroyed is ignored. Popups are in `popups.rs`; activation requests, in
//! `activation.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Bound;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustc_hash::FxHashMap;
use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::desktop::utils::bbox_from_surface_tree;
use smithay::utils::{Logical, Rectangle, Serial};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::xdg::decoration::XdgDecorationHandler;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, SurfaceCachedState, ToplevelStateSet, ToplevelSurface,
    XdgShellHandler, XdgShellState, XdgShellSurfaceUserData, XdgToplevelSurfaceData,
};
use wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use wayland_protocols::xdg::shell::server::{xdg_surface, xdg_toplevel};
use wayland_server::Resource;
use wayland_server::backend::ClientId;
use wayland_server::protocol::{wl_output, wl_seat, wl_surface::WlSurface};
use yuna_ipc::Refusal;
use yuna_layout::{MAX_SIZE, OpenOptions, WindowInfo};
use yuna_motion::Change;
use yuna_types::{OutputId, Rect, SeatId, Size, WindowId, WindowShell};

use crate::activation::TokenOrigin;
use crate::command::refusal;
use crate::compositor::{PageAsk, WindowDescription, WindowFrame, WindowPage};
use crate::events::{cut, cut_in_place};
use crate::frames::{HiddenWait, waits_for_frame};
use crate::render::x11_surface_size;
use crate::rest::DrawCause;
use crate::scale::asked_fractional_scale;
use crate::seats::seat_of_surface;
use crate::state::{ClientState, State, client_number};
use crate::xwayland::{X11Client, X11Toplevel};

/// The `xdg_toplevel` version that has the `suspended` state.
const SUSPENDED_SINCE: u32 = 6;

/// The most windows one client may have in the layout, so that one client cannot fill it alone
/// (see [`MAX_WINDOWS`]). A window over the cap is not shown, never a protocol error, so that its
/// client keeps its other windows and its user's data.
pub const MAX_WINDOWS_PER_CLIENT: usize = 1_000;

/// The most windows the layout holds, all clients together: the layout's operations and Yuna's
/// frame loop walk every window, linearly, at each commit and refresh, and each window holds
/// memory (ADR-0131). A window over the cap is treated as one over its client's cap.
pub const MAX_WINDOWS: usize = 10_000;

/// What Yuna keeps of a window, whichever shell its client speaks: one record for the layout,
/// the frame loop, input and captures, the shell behind it in [`Shell`]. Named after xdg-shell's
/// top-level surfaces: an X11 window Yuna manages is a top-level window too, a child of its root.
/// It is kept by its surface: an X11 window has one from its pairing (`xwayland/windows.rs`).
#[derive(Debug)]
pub(crate) struct Toplevel {
    pub shell: Shell,
    /// Its id in the layout, while it is mapped.
    pub window: Option<WindowId>,
    /// Asked before it was mapped, applied when it is.
    pub wants_fullscreen: bool,
    pub wants_full_width: bool,
    /// The minimum and maximum sizes last given to the layout.
    pub limits: (Size, Size),
    /// Its window geometry, from its last commit: where its window starts in its surface. An X11
    /// window's is in X11 pixels, from its frame extents (`xwayland/windows.rs`), and this stays
    /// empty.
    pub geometry: Rectangle<i32, Logical>,
    /// The output that tells it it is visible (`frames.rs`), from the last arrangement or the end
    /// of that output's motion; none when it is hidden.
    pub shown_on: Option<OutputId>,
    /// When its surfaces were last sent frame callbacks.
    pub last_frame_sent: Option<Duration>,
    /// The layout refused to open it: it has a buffer, but no output shows it.
    pub refused: bool,
    /// While no output shows it, hidden or refused, and it waits for frame callbacks, where it
    /// waits among the hidden windows waiting ([`HiddenFrames`](crate::frames::HiddenFrames)).
    pub hidden_wait: Option<HiddenWait>,
    /// From its first buffer, which opened it, to the arrangement that places it: its client's
    /// commit of that buffer, the cause of the frame of the output that first shows it, noted
    /// there by the arrangement alone (`frames.rs`); dropped if no output shows it then.
    pub opening: Option<DrawCause>,
    /// A request it made is owed a configure, even if nothing changes (xdg-shell); for an X11
    /// window, its rectangle and its states are set again.
    pub configure_owed: bool,
    /// An activation was refused, or came without a valid token, and the window has not had the
    /// seat's focus since (`activation.rs`).
    pub urgent: bool,
    /// The token of an activation asked before it was mapped: judged when it is.
    pub waiting_activation: Option<TokenOrigin>,
    /// The first configure sent with a size while the layout awaits its commit, after its
    /// output's change of mode asked it another size, or the command `SetFloatingSize` asked it
    /// one ([`State::set_floating_size`]): the commit that acknowledges it, or a later one,
    /// reaches the layout whatever its size, so that a client that keeps its size is placed by
    /// it again. An `xdg_toplevel`'s alone: an X11 window's record keeps its own.
    pub size_asked: Option<Serial>,
    /// Whose window it counts as against the cap on windows, while it is mapped.
    owner: Option<WindowOwner>,
}

/// What a window says of itself: its shell, its texts and its client's process, as
/// [`State::window_facts`] reads them for its description and its events.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WindowFacts {
    pub shell: WindowShell,
    /// Its application id, or an X11 window's `WM_CLASS` class.
    pub app_id: Option<String>,
    pub title: Option<String>,
    /// Its client's process, never Xwayland's (`WindowDescription::pid`).
    pub pid: Option<i32>,
}

/// Whose windows count together against [`MAX_WINDOWS_PER_CLIENT`]: an xdg-shell window's
/// Wayland client's, or an X11 window's X11 client's, never Xwayland's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum WindowOwner {
    Wayland(ClientId),
    X11(X11Client),
}

/// The shell behind a window: what its client speaks.
#[derive(Debug)]
pub(crate) enum Shell {
    /// An `xdg_toplevel`.
    Xdg(ToplevelSurface),
    /// An X11 window, through its seat's Xwayland.
    X11(X11Toplevel),
}

impl Toplevel {
    pub(crate) fn new(shell: Shell) -> Toplevel {
        Toplevel {
            shell,
            window: None,
            wants_fullscreen: false,
            wants_full_width: false,
            limits: (Size::default(), Size::default()),
            geometry: Rectangle::default(),
            shown_on: None,
            last_frame_sent: None,
            refused: false,
            hidden_wait: None,
            opening: None,
            configure_owed: false,
            urgent: false,
            waiting_activation: None,
            size_asked: None,
            owner: None,
        }
    }

    pub fn wl_surface(&self) -> &WlSurface {
        match &self.shell {
            Shell::Xdg(surface) => surface.wl_surface(),
            Shell::X11(x11) => &x11.surface,
        }
    }

    /// Its `xdg_toplevel`, for an xdg-shell window.
    pub fn xdg(&self) -> Option<&ToplevelSurface> {
        match &self.shell {
            Shell::Xdg(surface) => Some(surface),
            Shell::X11(_) => None,
        }
    }

    /// Its X11 window, for an X11 window.
    pub fn x11(&self) -> Option<&X11Toplevel> {
        match &self.shell {
            Shell::Xdg(_) => None,
            Shell::X11(x11) => Some(x11),
        }
    }

    /// Whether it has a buffer that no output shows: mapped on no output, or refused by the
    /// layout. Its content updates are discarded and its frame callbacks come at the hidden
    /// windows' rate, or never while it is minimised (`frames.rs`).
    pub fn is_unseen(&self) -> bool {
        match self.window {
            Some(_) => self.shown_on.is_none(),
            None => self.refused,
        }
    }
}

/// What a window is told at an arrangement (`frames.rs`), whichever its shell.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Told {
    /// The size it is asked; none keeps the last one.
    pub size: Option<Size>,
    /// Its place's top-left corner, where it is told it is; none keeps the last one. Only X11
    /// windows are told where they are.
    pub corner: Option<(f64, f64)>,
    pub fullscreen: bool,
    /// Its column is full width, or it is maximised: told to an X11 window shown, as
    /// `_NET_WM_STATE_MAXIMIZED`; a hidden one keeps the state it was told.
    pub full_width: bool,
    pub activated: bool,
    /// Hidden: on no output; `suspended` for xdg-shell, `_NET_WM_STATE_HIDDEN` for X11.
    pub hidden: bool,
    /// Minimised (ADR-0168): told to an X11 window as `WM_STATE` `IconicState`, and
    /// `_NET_WM_STATE_HIDDEN`; an xdg-shell window is told nothing more than it is hidden.
    pub minimised: bool,
}

/// The states a toplevel is told: tiled on all four edges always (ADR-0024), then fullscreen,
/// activated and suspended as given. Built in one order, so that equal sets compare equal and
/// an unchanged state sends no configure.
fn toplevel_states(fullscreen: bool, activated: bool, suspended: bool) -> ToplevelStateSet {
    let mut states = ToplevelStateSet::default();
    for state in [
        xdg_toplevel::State::TiledLeft,
        xdg_toplevel::State::TiledRight,
        xdg_toplevel::State::TiledTop,
        xdg_toplevel::State::TiledBottom,
    ] {
        states.set(state);
    }
    if fullscreen {
        states.set(xdg_toplevel::State::Fullscreen);
    }
    if activated {
        states.set(xdg_toplevel::State::Activated);
    }
    if suspended {
        states.set(xdg_toplevel::State::Suspended);
    }
    states
}

/// A size the layout asked, in whole logical units, as a configure carries it.
fn configure_size(size: Size) -> smithay::utils::Size<i32, Logical> {
    (size.w.round() as i32, size.h.round() as i32).into()
}

/// A client's minimum and maximum sizes as the layout takes them: 0 on an axis for none, never
/// above the layout's limit, and a maximum below its minimum dropped, so that a client's
/// nonsense never keeps its window from opening.
fn size_limits(surface: &WlSurface) -> (Size, Size) {
    let (min, max) = with_states(surface, |states| {
        let mut cached = states.cached_state.get::<SurfaceCachedState>();
        let current = cached.current();
        (current.min_size, current.max_size)
    });
    let axis = |min: i32, max: i32| {
        let min = f64::from(min).clamp(0.0, MAX_SIZE);
        let max = f64::from(max).clamp(0.0, MAX_SIZE);
        (min, if max < min { 0.0 } else { max })
    };
    let (min_w, max_w) = axis(min.w, max.w);
    let (min_h, max_h) = axis(min.h, max.h);
    (Size { w: min_w, h: min_h }, Size { w: max_w, h: max_h })
}

/// The frame of X11 window `window`, whose surface is `size` X11 pixels and whose frame extents
/// are `[left, right, top, bottom]`, at XWayland's scale `scale`: in logical units, its window
/// geometry past its frame extents. None when the extents leave it no area.
fn x11_window_frame(
    window: WindowId,
    size: (i32, i32),
    [left, right, top, bottom]: [u32; 4],
    scale: f64,
) -> Option<WindowFrame> {
    let logical = |pixels: i64| pixels as f64 / scale;
    let inside =
        |side: i32, before: u32, after: u32| i64::from(side) - i64::from(before) - i64::from(after);
    let (inner_w, inner_h) = (inside(size.0, left, right), inside(size.1, top, bottom));
    if inner_w <= 0 || inner_h <= 0 {
        return None;
    }
    Some(WindowFrame {
        id: window,
        geometry_offset: (logical(i64::from(left)), logical(i64::from(top))),
        geometry_size: (logical(inner_w), logical(inner_h)),
        surface_size: Some((logical(i64::from(size.0)), logical(i64::from(size.1)))),
        client_scale: scale,
    })
}

/// A toplevel's window geometry: the one it set, within its surfaces' bounding box, or that
/// box.
fn window_geometry(surface: &WlSurface) -> Rectangle<i32, Logical> {
    let bbox = bbox_from_surface_tree(surface, (0, 0));
    let set = with_states(surface, |states| {
        states
            .cached_state
            .get::<SurfaceCachedState>()
            .current()
            .geometry
    });
    set.and_then(|geometry| geometry.intersection(bbox))
        .unwrap_or(bbox)
}

/// The window geometry's size as the layout takes it; none when empty or beyond its limit.
fn committed_size(geometry: Rectangle<i32, Logical>) -> Option<Size> {
    let size = Size {
        w: f64::from(geometry.size.w),
        h: f64::from(geometry.size.h),
    };
    let valid = |side: f64| side > 0.0 && side <= MAX_SIZE;
    (valid(size.w) && valid(size.h)).then_some(size)
}

/// The serial of the configure `surface`'s client had acknowledged when it made its current
/// commit; none before its first acknowledgement.
fn acked_serial(surface: &ToplevelSurface) -> Option<Serial> {
    surface.with_cached_state(|state| state.last_acked.as_ref().map(|configure| configure.serial))
}

/// Ends the client that gave a surface a second role object of a kind it has a live one of
/// already, an `xdg_toplevel` or an `xdg_popup`, with xdg-shell's `already_constructed` on the
/// new object's `xdg_surface`. Smithay refuses a surface another role, but gives it the one it
/// has again, while xdg-shell allows one role object at a time.
pub(crate) fn refuse_second_role(role: &impl Resource) {
    if let Some(data) = role.data::<XdgShellSurfaceUserData>() {
        data.xdg_surface().post_error(
            xdg_surface::Error::AlreadyConstructed,
            "the surface has a live role object of this kind already",
        );
    }
}

/// An output as the descriptions of windows read it (`State::describe_window`): where its frame
/// draws each window now, each window's place, and when its motion ends.
struct OutputNow {
    drawn: FxHashMap<WindowId, Rect>,
    places: FxHashMap<WindowId, Rect>,
    motion_ends: Option<Duration>,
}

/// The outputs the descriptions of windows read, each once, when a window it shows is first
/// described; none for an output Yuna no longer holds.
#[derive(Default)]
struct OutputsNow(FxHashMap<OutputId, Option<OutputNow>>);

/// What a walk for pages of windows read (`State::describe_windows_pages`), which
/// [`Counters`](crate::Counters) adds up.
#[derive(Debug, Default)]
pub(crate) struct PagesRead {
    /// The windows walked in id order, every seat's.
    pub walked: u64,
    /// The window states read from the layout, in its one walk: every window's.
    pub states: u64,
    /// The windows whose application id or process a page's filters read.
    pub facts: u64,
    /// The windows the pages described: those they give.
    pub described: u64,
}

/// A window's application id and process as the filters of pages compare them: each read the
/// first time a filter asks for it, then kept for every other page, and nothing else of the
/// window read.
#[derive(Default)]
struct FilterFacts {
    app_id: Option<Option<String>>,
    pid: Option<Option<i32>>,
}

impl FilterFacts {
    /// Whether the window of `toplevel` passes the filters of `ask`. An application id within
    /// [`MAX_EVENT_TEXT`](yuna_ipc::MAX_EVENT_TEXT) bytes, as a description gives it, finds the
    /// windows whose own id begins with it once cut; a longer one is compared whole, so that it
    /// finds its own window alone.
    fn pass(&mut self, state: &State, toplevel: &Toplevel, ask: &PageAsk<'_>) -> bool {
        if let Some(app_id) = ask.app_id {
            let own = self
                .app_id
                .get_or_insert_with(|| state.window_app_id(toplevel));
            let matches = if app_id.len() > yuna_ipc::MAX_EVENT_TEXT {
                own.as_deref() == Some(app_id)
            } else {
                own.as_deref().map(cut) == Some(app_id)
            };
            if !matches {
                return false;
            }
        }
        if let Some(pid) = ask.pid {
            let own = *self.pid.get_or_insert_with(|| state.window_pid(toplevel));
            if own != Some(pid) {
                return false;
            }
        }
        true
    }

    /// Whether a filter read anything of the window.
    fn read_any(&self) -> bool {
        self.app_id.is_some() || self.pid.is_some()
    }
}

/// Whether `surface` has a buffer: what a window shows, and maps at.
pub(crate) fn has_buffer(surface: &WlSurface) -> bool {
    with_renderer_surface_state(surface, |state| state.buffer().is_some()).unwrap_or(false)
}

impl State {
    /// A commit in the toplevel whose surface is `root`, `surfaces` those it applied: reads the
    /// window's state once for them all.
    pub(crate) fn toplevel_committed(&mut self, root: &WlSurface, surfaces: &[WlSurface]) {
        let Some(toplevel) = self.toplevels.get(&root.id()) else {
            return;
        };
        let mapped = toplevel.window.is_some();
        let buffer = has_buffer(root);
        let Some(xdg) = toplevel.xdg() else {
            self.x11_toplevel_committed(root, mapped, buffer);
            self.schedule_for_commit(root, surfaces);
            return;
        };
        match (mapped, buffer) {
            (true, true) => self.update_window(root),
            (true, false) => self.unmap(root),
            (false, true) => self.map(root),
            (false, false) => {
                // The initial commit, or one again after the client unmapped its window.
                let opening = !xdg.is_initial_configure_sent();
                if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                    toplevel.refused = false;
                }
                self.hidden_window_stops_waiting(root);
                if opening {
                    self.send_opening_configure(root);
                }
            }
        }
        self.schedule_for_commit(root, surfaces);
    }

    /// The surface of the parent of the toplevel of `surface`, if neither is mapped yet: the toplevel
    /// opens beside its parent only if its parent opened first ([`State::open_options`]).
    pub(crate) fn unmapped_parent_of_unmapped(&self, surface: &WlSurface) -> Option<WlSurface> {
        let toplevel = self.toplevels.get(&surface.id())?;
        if toplevel.window.is_some() {
            return None;
        }
        let parent = match &toplevel.shell {
            Shell::Xdg(surface) => surface.parent(),
            Shell::X11(x11) => self.x11_parent(x11),
        }?;
        self.toplevels
            .get(&parent.id())
            .is_some_and(|parent| parent.window.is_none())
            .then_some(parent)
    }

    /// What the layout needs to open the toplevel of `root`, from what its client asked, and
    /// whether its seat opens windows floating, as `--floating` and a test seam set it
    /// (`Compositor::set_seat_opens_floating`).
    fn open_options(&self, root: &WlSurface) -> OpenOptions {
        let Some(toplevel) = self.toplevels.get(&root.id()) else {
            return OpenOptions::default();
        };
        let (min_size, max_size) = size_limits(root);
        let parent = toplevel
            .xdg()
            .and_then(ToplevelSurface::parent)
            .and_then(|parent| self.toplevels.get(&parent.id()))
            .and_then(|parent| parent.window);
        let floating = self
            .seat(seat_of_surface(root))
            .is_some_and(|seat| seat.opens_floating);
        OpenOptions {
            floating,
            fullscreen: toplevel.wants_fullscreen,
            parent,
            min_size,
            max_size,
            ..OpenOptions::default()
        }
    }

    /// A configure before the window is mapped: the size it will open at, so that its client
    /// draws its first frame at it (ADR-0026), and the fullscreen state it asked.
    fn send_opening_configure(&mut self, root: &WlSurface) {
        let options = self.open_options(root);
        let size = self
            .layout
            .size_on_open(seat_of_surface(root), &options)
            .unwrap_or_else(|error| {
                tracing::warn!(error = %refusal(error), "no size foretold for a new window; letting it choose");
                Size::default()
            });
        let Some(toplevel) = self.toplevels.get(&root.id()) else {
            return;
        };
        let Some(surface) = toplevel.xdg().cloned() else {
            return;
        };
        let fullscreen = toplevel.wants_fullscreen;
        surface.with_pending_state(|state| {
            state.size = Some(configure_size(size));
            state.states = toplevel_states(fullscreen, false, false);
        });
        surface.send_configure();
        self.counters.configures += 1;
    }

    /// The toplevel's first buffer: it opens in the layout, its size known, unless it would pass
    /// a cap on windows. An X11 window opens here once it is mapped, paired and has a buffer
    /// (`xwayland/windows.rs`), which may be outside any commit. A window refused, by a cap or
    /// by the layout, gets its frame callbacks at the hidden windows' rate
    /// ([`State::hidden_window_may_wait`]).
    pub(crate) fn map(&mut self, root: &WlSurface) {
        if let Some(cap) = self.window_cap_passed(root) {
            self.refuse_over_cap(root, cap);
            self.hidden_window_may_wait(root);
            return;
        }
        let x11 = self
            .toplevels
            .get(&root.id())
            .and_then(|toplevel| toplevel.x11().cloned());
        let (options, geometry) = match x11 {
            Some(x11) => (self.x11_open_options(&x11), Rectangle::default()),
            None => {
                let geometry = window_geometry(root);
                let mut options = self.open_options(root);
                options.committed = committed_size(geometry);
                (options, geometry)
            }
        };
        let limits = (options.min_size, options.max_size);
        let owner = self.owner_of(root);
        let window = WindowId(self.next_window_id);
        // On its client's seat: the one whose socket it came through (ADR-0078).
        if let Err(error) = self
            .layout
            .open_window(seat_of_surface(root), window, options)
        {
            // Its client may commit many times; the first refusal says it.
            if let Some(toplevel) = self.toplevels.get_mut(&root.id())
                && !std::mem::replace(&mut toplevel.refused, true)
            {
                tracing::warn!(error = %refusal(error), "the layout refuses a window; it is not shown");
            }
            self.hidden_window_may_wait(root);
            return;
        }
        self.next_window_id += 1;
        self.windows.insert(window, root.id());
        self.window_ids.insert(window);
        self.events.window_opened(window, seat_of_surface(root));
        if let Some(owner) = &owner {
            *self.window_counts.entry(owner.clone()).or_default() += 1;
        }
        self.hidden_window_stops_waiting(root);
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        toplevel.window = Some(window);
        toplevel.owner = owner;
        toplevel.refused = false;
        toplevel.limits = limits;
        toplevel.geometry = geometry;
        if toplevel.wants_full_width
            && let Err(error) = self.layout.set_full_width(window, true)
        {
            tracing::debug!(error = %refusal(error), window = window.0, "full width refused");
        }
        let waiting_activation = toplevel.waiting_activation.take();
        toplevel.opening = Some(DrawCause::Commit(client_number(root)));
        tracing::debug!(window = window.0, "window opened");
        self.mark_window_opened(Change::Animated);
        if let Some(token) = waiting_activation {
            self.activate(window, token);
        }
    }

    /// The cap a new window of the client of `root` would pass, if any. A window counts from its
    /// mapping to its closing. An X11 window's client is the X11 client behind it, not
    /// Xwayland, which is one Wayland client for all of its seat's X11 programs (ADR-0067); an
    /// xdg-shell window's is its Wayland client.
    fn window_cap_passed(&self, root: &WlSurface) -> Option<&'static str> {
        if self.windows.len() >= MAX_WINDOWS {
            return Some("the layout holds its most windows");
        }
        // Counted as windows map and close: a window refused tries again at each commit, and
        // thousands of them must not each walk every window.
        let of_client = self
            .owner_of(root)
            .and_then(|owner| self.window_counts.get(&owner))
            .copied()
            .unwrap_or(0);
        (of_client >= MAX_WINDOWS_PER_CLIENT).then_some("its client has its most windows")
    }

    /// Whose window the toplevel of `root` counts as: its X11 client's for an X11 window, else
    /// its Wayland client's; none for a surface whose client is gone.
    fn owner_of(&self, root: &WlSurface) -> Option<WindowOwner> {
        let x11 = self
            .toplevels
            .get(&root.id())
            .and_then(|toplevel| toplevel.x11().map(X11Toplevel::client));
        match x11 {
            Some(client) => Some(WindowOwner::X11(client)),
            None => root
                .client()
                .map(|client| WindowOwner::Wayland(client.id())),
        }
    }

    /// Refuses the toplevel of `root` a place in the layout, as the layout's own refusal does:
    /// not shown, its frame callbacks at the hidden windows' rate. Logged once per client, which
    /// may try many windows: once per X11 client for an X11 window.
    fn refuse_over_cap(&mut self, root: &WlSurface, cap: &str) {
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        toplevel.refused = true;
        let first = match toplevel.x11().map(X11Toplevel::client) {
            Some(client) => self.x11.first_refusal_of(client),
            None => root
                .client()
                .and_then(|client| {
                    client
                        .get_data::<ClientState>()
                        .map(|state| !state.window_cap_logged.swap(true, Ordering::Relaxed))
                })
                .unwrap_or(true),
        };
        if first {
            tracing::warn!(cap, "a window is not shown; said once per client");
        }
    }

    /// A commit of a mapped toplevel: its limits and window geometry go to the layout when they
    /// changed, and its geometry, changed or not, when the commit answers the size its output's
    /// change of mode, or the command `SetFloatingSize`, asked ([`Toplevel::size_asked`]).
    fn update_window(&mut self, root: &WlSurface) {
        let geometry = window_geometry(root);
        let limits = size_limits(root);
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        let Some(window) = toplevel.window else {
            return;
        };
        let mut changed = false;
        if limits != toplevel.limits {
            toplevel.limits = limits;
            match self.layout.set_size_limits(window, limits.0, limits.1) {
                Ok(()) => changed = true,
                Err(error) => {
                    tracing::debug!(error = %refusal(error), window = window.0, "limits refused")
                }
            }
        }
        // A geometry that only moves in its surface changes where the surface is drawn, which
        // the commit's frame redraws, not the layout.
        let resized = geometry.size != toplevel.geometry.size;
        toplevel.geometry = geometry;
        let answers = match (&toplevel.shell, toplevel.size_asked) {
            (Shell::Xdg(surface), Some(asked)) => {
                acked_serial(surface).is_some_and(|acked| acked.is_no_older_than(&asked))
            }
            _ => false,
        };
        if (resized || answers)
            && let Some(size) = committed_size(geometry)
        {
            toplevel.size_asked = None;
            match self.layout.commit_size(window, size) {
                Ok(()) => changed = true,
                Err(error) => {
                    tracing::debug!(error = %refusal(error), window = window.0, "size refused")
                }
            }
        }
        if changed {
            self.mark_layout_changed(Change::Animated);
        }
    }

    /// The toplevel committed without a buffer: it leaves the layout, and must start again with
    /// an initial commit, as xdg-shell says.
    pub(crate) fn unmap(&mut self, root: &WlSurface) {
        self.close(root);
        if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
            toplevel.wants_fullscreen = false;
            toplevel.wants_full_width = false;
        }
    }

    /// Takes the toplevel of `root` out of the layout and off its output, and dismisses its
    /// popups.
    pub(crate) fn close(&mut self, root: &WlSurface) {
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        let Some(window) = toplevel.window.take() else {
            return;
        };
        let shown_on = toplevel.shown_on.take();
        if let Some(owner) = toplevel.owner.take()
            && let Some(count) = self.window_counts.get_mut(&owner)
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.window_counts.remove(&owner);
            }
        }
        toplevel.limits = (Size::default(), Size::default());
        toplevel.geometry = Rectangle::default();
        toplevel.urgent = false;
        toplevel.size_asked = None;
        toplevel.opening = None;
        self.windows.remove(&window);
        self.window_ids.remove(&window);
        // Neither shown nor refused, it gets no callbacks until it opens again.
        self.hidden_window_stops_waiting(root);
        // Read now, while its toplevel lives, if no build told it opened: the build tells it
        // opened, then closed.
        let facts = self
            .events
            .awaits_opening(window)
            .then(|| self.toplevels.get(&root.id()).map(|t| self.window_facts(t)))
            .flatten();
        self.events.window_closed(window, facts, &self.layout);
        if let Some(output) = shown_on {
            self.leave_output(root, output);
        }
        // After `leave_output`, which reaches the popups through their window's tree.
        self.dismiss_popups_of(root);
        if let Err(error) = self.layout.close_window(window) {
            tracing::warn!(error = %refusal(error), window = window.0, "closing a window failed");
        }
        tracing::debug!(window = window.0, "window closed");
        self.surfaces_gone = true;
        self.mark_layout_changed(Change::Animated);
    }

    /// The toplevel of `root` is gone, or its surface is: its window closes and Yuna forgets it.
    pub(crate) fn toplevel_gone(&mut self, root: &WlSurface) {
        self.close(root);
        self.hidden_window_stops_waiting(root);
        self.toplevels.remove(&root.id());
    }

    /// Tells a mapped window what an arrangement says of it, `told`: an `xdg_toplevel` its size
    /// and states, an X11 window its rectangle and states (`xwayland/windows.rs`). Each is told
    /// only what changed since it was last told, or what a request of its client is owed.
    pub(crate) fn tell(&mut self, root: &WlSurface, told: Told) {
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        let owed = std::mem::take(&mut toplevel.configure_owed);
        match &toplevel.shell {
            Shell::Xdg(surface) => {
                let surface = surface.clone();
                let window = toplevel.window;
                let sent = self.configure(&surface, told, owed);
                let awaits = window.is_some_and(|window| self.layout.awaits_commit(window));
                if let (Some(serial), Some(_), true) = (sent, told.size, awaits)
                    && let Some(toplevel) = self.toplevels.get_mut(&root.id())
                    && toplevel.size_asked.is_none()
                {
                    toplevel.size_asked = Some(serial);
                }
            }
            Shell::X11(x11) => {
                let x11 = x11.clone();
                let shown_on = toplevel.shown_on;
                self.tell_x11(&x11, told, shown_on, owed);
            }
        }
    }

    /// Tells an `xdg_toplevel` its size and states, if they changed since its last configure, or
    /// if a request of its client is owed one, and returns the configure's serial; none when
    /// nothing was sent. A size of none keeps the last one. `suspended` reaches only clients
    /// whose version has it.
    fn configure(&mut self, surface: &ToplevelSurface, told: Told, owed: bool) -> Option<Serial> {
        let suspended = told.hidden && surface.version() >= SUSPENDED_SINCE;
        surface.with_pending_state(|state| {
            if let Some(size) = told.size {
                state.size = Some(configure_size(size));
            }
            state.states = toplevel_states(told.fullscreen, told.activated, suspended);
        });
        let sent = surface
            .send_pending_configure()
            .or_else(|| owed.then(|| surface.send_configure()));
        if sent.is_some() {
            self.counters.configures += 1;
        }
        sent
    }

    /// Makes the decoration server side, and tells the client so when it is past its first
    /// configure: xdg-decoration asks for a configure after each request (ADR-0024).
    fn decorate_on_server_side(&mut self, toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_configure();
            self.counters.configures += 1;
        }
    }

    /// Asks `window`'s client to close it, whichever its shell (the command `CloseWindow`).
    pub(crate) fn close_window(&mut self, window: WindowId) -> Result<(), Refusal> {
        let toplevel = self
            .windows
            .get(&window)
            .and_then(|surface| self.toplevels.get(surface))
            .ok_or(Refusal::UnknownWindow(window))?;
        match &toplevel.shell {
            Shell::Xdg(surface) => surface.send_close(),
            Shell::X11(x11) => {
                let x11 = x11.clone();
                self.close_x11(&x11);
            }
        }
        Ok(())
    }

    /// The window whose own surface is the `wl_surface` of protocol id `surface` in `client`:
    /// none for a client the display no longer serves, an id that names no `wl_surface` of it,
    /// and a surface that is no mapped window's (`Compositor::window_of_surface`, a test seam).
    pub(crate) fn window_of_client_surface(
        &self,
        client: &ClientId,
        surface: u32,
    ) -> Option<WindowId> {
        let object = self
            .display_handle
            .backend_handle()
            .object_for_protocol_id(client.clone(), WlSurface::interface(), surface)
            .ok()?;
        self.toplevels.get(&object)?.window
    }

    /// Moves floating `window` to (`x`, `y`), logical units from its output's top-left corner,
    /// at the size it is drawn at, as [`Layout::set_floating_rect`] keeps enough of it on the
    /// output to grab it (`Compositor::place_window`, a test seam). Its seat's outputs show it
    /// there at their next refresh, without motion. Refused for an unknown, tiled or minimised
    /// window, and one its output does not show: on a workspace not shown, or under a fullscreen
    /// window.
    ///
    /// [`Layout::set_floating_rect`]: yuna_layout::Layout::set_floating_rect
    pub(crate) fn place_floating_window(
        &mut self,
        window: WindowId,
        x: f64,
        y: f64,
    ) -> Result<(), Refusal> {
        let info = self
            .layout
            .window(window)
            .ok_or(Refusal::UnknownWindow(window))?;
        if info.minimised {
            return Err(Refusal::WindowMinimised);
        }
        if !info.floating {
            return Err(Refusal::WindowTiled);
        }
        let output = info.output.ok_or(Refusal::WindowWithoutOutput)?;
        let placed = self
            .layout
            .arrange(output)
            .map_err(refusal)?
            .into_iter()
            .find(|placed| placed.window == window)
            .ok_or(Refusal::WindowNotShown)?;
        let output_rect = self.layout.output_rect(output).map_err(refusal)?;
        // Floating rectangles are kept from the working area's corner, the output's own until
        // layer shell's zones narrow it.
        let working = self
            .layout
            .shown_workspaces(output)
            .map_err(refusal)?
            .main
            .working;
        // The size it is drawn at is its floating rectangle's while its client chooses its own
        // size, as every window does today: the layout then counts no resize, asks no new size,
        // and no configure follows.
        let rect = Rect::new(
            output_rect.x + x - working.x,
            output_rect.y + y - working.y,
            placed.rect.w,
            placed.rect.h,
        );
        self.layout
            .set_floating_rect(window, rect)
            .map_err(refusal)?;
        self.mark_layout_changed(Change::InstantFor(BTreeSet::from([info.seat])));
        Ok(())
    }

    /// Every window the layout holds, in the order they opened: where each is drawn now, and
    /// its place.
    pub(crate) fn describe_windows(&self) -> Vec<WindowDescription> {
        let now = self.clock.now();
        let mut outputs = OutputsNow::default();
        // Every window's state in one walk of the layout, not one search of a workspace's
        // windows each.
        let mut states: FxHashMap<WindowId, WindowInfo> =
            self.layout.window_states().into_iter().collect();
        // The ids in order are the order windows opened in.
        self.window_ids
            .iter()
            .filter_map(|&window| {
                let toplevel = self.toplevel_of_window(window)?;
                let info = states.remove(&window)?;
                let facts = self.window_facts(toplevel);
                Some(self.describe_window(window, toplevel, facts, info, &mut outputs, now))
            })
            .collect()
    }

    /// The pages `asks` ask for (`Compositor::windows_pages`), in their order, each window
    /// described as [`State::describe_windows`] describes it, and what the walk read for them.
    ///
    /// One walk serves every page. The layout's window states are read once, every window's
    /// (`Layout::window_states`), never a search of a workspace's windows for each window. The
    /// windows are walked in id order from the lowest cursor, until each page is full and has
    /// met one more window that it takes, or none is left: a page knows whether more windows
    /// match after it without describing them. A window's application id and process are read
    /// only when a page of its seat filters by them, once for every page, and nothing else of
    /// it, its title least. The windows the pages give are the only ones described.
    pub(crate) fn describe_windows_pages(
        &self,
        asks: &[PageAsk<'_>],
    ) -> (Vec<WindowPage>, PagesRead) {
        let mut read = PagesRead::default();
        if asks.is_empty() {
            return (Vec::new(), read);
        }
        let states: FxHashMap<WindowId, WindowInfo> =
            self.layout.window_states().into_iter().collect();
        read.states = states.len() as u64;
        let mut listed: Vec<Vec<WindowId>> = vec![Vec::new(); asks.len()];
        let mut more = vec![false; asks.len()];
        let mut open = asks.len();
        // `None`, a page from the first window, is the lowest cursor.
        let from = asks.iter().map(|ask| ask.after).min().flatten();
        let walk = self.window_ids.range((
            from.map_or(Bound::Unbounded, Bound::Excluded),
            Bound::Unbounded,
        ));
        for &window in walk {
            if open == 0 {
                break;
            }
            read.walked += 1;
            let (Some(info), Some(toplevel)) =
                (states.get(&window), self.toplevel_of_window(window))
            else {
                continue;
            };
            let mut facts = FilterFacts::default();
            for (index, ask) in asks.iter().enumerate() {
                let looking = !more[index]
                    && ask.seat == info.seat
                    && ask.after.is_none_or(|after| window > after);
                if !looking || !facts.pass(self, toplevel, ask) {
                    continue;
                }
                if listed[index].len() < ask.limit {
                    listed[index].push(window);
                } else {
                    more[index] = true;
                    open -= 1;
                }
            }
            read.facts += u64::from(facts.read_any());
        }
        let now = self.clock.now();
        let mut outputs = OutputsNow::default();
        let pages = listed
            .into_iter()
            .zip(more)
            .map(|(listed, more)| {
                let windows: Vec<WindowDescription> = listed
                    .into_iter()
                    .filter_map(|window| {
                        let toplevel = self.toplevel_of_window(window)?;
                        // Cloned: two pages may give the same window.
                        let info = states.get(&window)?.clone();
                        let facts = self.window_facts(toplevel);
                        Some(self.describe_window(window, toplevel, facts, info, &mut outputs, now))
                    })
                    .collect();
                read.described += windows.len() as u64;
                WindowPage { windows, more }
            })
            .collect();
        (pages, read)
    }

    /// The frames of `seat`'s windows ([`Compositor::window_frames`](crate::Compositor::window_frames)).
    pub(crate) fn describe_window_frames(&self, seat: SeatId) -> Vec<WindowFrame> {
        self.window_ids
            .iter()
            .filter(|&&window| self.layout.seat_of_window(window) == Some(seat))
            .filter_map(|&window| self.window_frame(window, self.toplevel_of_window(window)?))
            .collect()
    }

    /// The frame of `window`, whose record is `toplevel`: an xdg-shell window's from its last
    /// commit; an X11 window's from its surface and its frame extents, in X11 pixels divided by
    /// XWayland's scale. None without a window geometry.
    fn window_frame(&self, window: WindowId, toplevel: &Toplevel) -> Option<WindowFrame> {
        let surface = toplevel.wl_surface();
        if let Some(x11) = toplevel.x11() {
            let size = x11_surface_size(surface, x11.scale)?;
            let extents = self.x11.frame_extents(x11);
            let extents = [extents.left, extents.right, extents.top, extents.bottom];
            return x11_window_frame(window, (size.w, size.h), extents, x11.scale);
        }
        let geometry = toplevel.geometry;
        if geometry.size.w <= 0 || geometry.size.h <= 0 {
            return None;
        }
        let rendered = with_renderer_surface_state(surface, |state| {
            (state.surface_size(), state.buffer_scale())
        });
        let surface_size = rendered
            .and_then(|(size, _)| size)
            .map(|size| (f64::from(size.w), f64::from(size.h)));
        let buffer_scale = rendered.map_or(1, |(_, scale)| scale.max(1));
        let client_scale =
            with_states(surface, asked_fractional_scale).unwrap_or(f64::from(buffer_scale));
        Some(WindowFrame {
            id: window,
            geometry_offset: (f64::from(geometry.loc.x), f64::from(geometry.loc.y)),
            geometry_size: (f64::from(geometry.size.w), f64::from(geometry.size.h)),
            surface_size,
            client_scale,
        })
    }

    /// The record of `window`, one the layout holds.
    fn toplevel_of_window(&self, window: WindowId) -> Option<&Toplevel> {
        self.toplevels.get(self.windows.get(&window)?)
    }

    /// `window`, whose record is `toplevel`, as it says of itself (`facts`) and as the layout
    /// holds it (`info`): where its output's frame draws it at `now`, and its place there, that
    /// output read from `outputs`, and into it the first time. Its workspace's id is read from
    /// the layout's record of it (`Layout::window_place`), at a cost that grows with its seat's
    /// workspaces, never with their windows; its texts are cut as its events cut them.
    fn describe_window(
        &self,
        window: WindowId,
        toplevel: &Toplevel,
        facts: WindowFacts,
        info: WindowInfo,
        outputs: &mut OutputsNow,
        now: Duration,
    ) -> WindowDescription {
        let WindowFacts {
            shell,
            app_id,
            title,
            pid,
        } = facts;
        // A minimised window is on no output, before the arrangement that tells it so.
        let shown_on = toplevel.shown_on.filter(|_| !info.minimised);
        let on_output = shown_on.and_then(|output| self.output_now(output, outputs, now));
        let rect = on_output.and_then(|output| output.drawn.get(&window).copied());
        let place = on_output.and_then(|output| output.places.get(&window).copied());
        let motion_ends = on_output.and_then(|output| output.motion_ends);
        WindowDescription {
            id: window,
            shell,
            app_id: app_id.map(cut_in_place),
            title: title.map(cut_in_place),
            pid,
            seat: info.seat,
            output: shown_on,
            workspace_id: self
                .layout
                .window_place(window)
                .map(|place| place.workspace),
            workspace: info.workspace.map(cut_in_place),
            rect,
            place,
            motion_ends,
            focused: self.layout.focused(info.seat) == Some(window),
            floating: info.floating,
            fullscreen: info.fullscreen,
            minimised: info.minimised,
            unresponsive: toplevel.x11().is_some_and(|x11| self.x11_unresponsive(x11)),
        }
    }

    /// Output `id` at `now`, as hit tests read it, from `outputs`, read into it the first time:
    /// where its frame draws each window and each window's place, read once for all its windows.
    /// None for an output Yuna no longer holds.
    fn output_now<'a>(
        &self,
        id: OutputId,
        outputs: &'a mut OutputsNow,
        now: Duration,
    ) -> Option<&'a OutputNow> {
        outputs
            .0
            .entry(id)
            .or_insert_with(|| {
                let output = self.outputs.iter().find(|output| output.id == id)?;
                let at = output.motion_read_at(now);
                let drawn = self
                    .motion
                    .frame(id, at)
                    .windows
                    .iter()
                    .map(|drawn| (drawn.window, drawn.rect))
                    .collect();
                let places = output
                    .placed
                    .iter()
                    .map(|placed| (placed.window, placed.rect))
                    .collect();
                Some(OutputNow {
                    drawn,
                    places,
                    motion_ends: self.motion.end(id, at),
                })
            })
            .as_ref()
    }

    /// What the window of `toplevel` says of itself now: its shell, application id, title, and
    /// its client's process. An X11 window's are Yuna's record of it, none once that is gone.
    pub(crate) fn window_facts(&self, toplevel: &Toplevel) -> WindowFacts {
        // Xwayland's credentials are Yuna's own, through its socket pair: never an X11 window's
        // process.
        if let Some(x11) = toplevel.x11() {
            let (app_id, title, pid) = self.x11.describe(x11);
            return WindowFacts {
                shell: WindowShell::X11,
                app_id,
                title,
                pid,
            };
        }
        let root = toplevel.wl_surface();
        let (app_id, title) = with_states(root, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|data| {
                    let data = data.lock().unwrap_or_else(PoisonError::into_inner);
                    (data.app_id.clone(), data.title.clone())
                })
                .unwrap_or_default()
        });
        WindowFacts {
            shell: WindowShell::Xdg,
            app_id,
            title,
            pid: self.client_pid(root),
        }
    }

    /// The application id of the window of `toplevel`, as [`State::window_facts`] gives it,
    /// without its other facts: an xdg-shell window's title is not read. An X11 window's is read
    /// from Yuna's record of it with its title (`X11Windows::describe`).
    fn window_app_id(&self, toplevel: &Toplevel) -> Option<String> {
        if let Some(x11) = toplevel.x11() {
            return self.x11.describe(x11).0;
        }
        with_states(toplevel.wl_surface(), |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>()?;
            let data = data.lock().unwrap_or_else(PoisonError::into_inner);
            data.app_id.clone()
        })
    }

    /// The process of the window of `toplevel`'s client, as [`State::window_facts`] gives it,
    /// without its other facts.
    fn window_pid(&self, toplevel: &Toplevel) -> Option<i32> {
        match toplevel.x11() {
            Some(x11) => self.x11.describe(x11).2,
            None => self.client_pid(toplevel.wl_surface()),
        }
    }

    /// The process of `root`'s Wayland client, as the kernel gives it for the client's socket.
    fn client_pid(&self, root: &WlSurface) -> Option<i32> {
        root.client()
            .and_then(|client| client.get_credentials(&self.display_handle).ok())
            .map(|credentials| credentials.pid)
    }

    fn window_of(&self, surface: &ToplevelSurface) -> Option<WindowId> {
        self.toplevels
            .get(&surface.wl_surface().id())
            .and_then(|toplevel| toplevel.window)
    }

    /// Fullscreen asked by a client. Mapped, the layout decides: the next arrangement answers
    /// with a configure, changed or not; a refusal is logged and answered at once with the
    /// configure it has. Before it is mapped, the window will open so, and a configure says it
    /// if the first one is past.
    fn request_fullscreen(&mut self, surface: &ToplevelSurface, fullscreen: bool) {
        let root = surface.wl_surface().clone();
        let result = self.window_of(surface).map(|window| {
            self.events.window_state_changed(window);
            (window, self.layout.set_fullscreen(window, fullscreen))
        });
        match result {
            Some((window, outcome)) => self.answer_request(&root, window, outcome),
            None => {
                if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                    toplevel.wants_fullscreen = fullscreen;
                }
                self.answer_before_mapping(&root);
            }
        }
    }

    /// Maximised asked by a client: full width in the layout, answered as fullscreen is.
    fn request_full_width(&mut self, surface: &ToplevelSurface, full_width: bool) {
        let root = surface.wl_surface().clone();
        let result = self
            .window_of(surface)
            .map(|window| (window, self.layout.set_full_width(window, full_width)));
        match result {
            Some((window, outcome)) => self.answer_request(&root, window, outcome),
            None => {
                if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                    toplevel.wants_full_width = full_width;
                }
                self.answer_before_mapping(&root);
            }
        }
    }

    /// Minimising asked by a window's client, whichever its shell
    /// ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)),
    /// done by [`State::minimise_window`]. Asked before the window is mapped, it is ignored:
    /// xdg-shell owes no answer, and the window opens shown.
    pub(crate) fn request_minimise(&mut self, root: &WlSurface) {
        // A window whose first image is not drawn yet opens now.
        let unmapped = self
            .toplevels
            .get(&root.id())
            .is_some_and(|toplevel| toplevel.window.is_none());
        if unmapped {
            self.apply_waiting(root);
        }
        let Some(window) = self
            .toplevels
            .get(&root.id())
            .and_then(|toplevel| toplevel.window)
        else {
            tracing::debug!("minimising a window not mapped is ignored");
            return;
        };
        if let Err(refused) = self.minimise_window(window) {
            tracing::warn!(error = %refused, window = window.0, "minimising failed");
        }
    }

    /// Minimises `window`, the one way whoever asks: its client, through
    /// [`State::request_minimise`], or a caller, through the command `Minimise`
    /// ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
    /// The layout takes the window out, and the next arrangement tells it it is hidden, an X11
    /// window `IconicState` and `_NET_WM_STATE_HIDDEN` too, after which it gets nothing, frame
    /// callbacks included, until activation or `FocusWindow` brings it back. A window minimised
    /// already is left as it is, and nothing is arranged for it. Refused as the layout refuses,
    /// for a window it does not hold.
    pub(crate) fn minimise_window(&mut self, window: WindowId) -> Result<(), Refusal> {
        if self.layout.is_minimised(window) {
            return Ok(());
        }
        self.layout.minimise(window).map_err(refusal)?;
        self.events.window_state_changed(window);
        // It waits for nothing from now on, not even until the arrangement. A window the layout
        // holds with no client (a test seam) has nothing to wait for.
        let root = self
            .windows
            .get(&window)
            .and_then(|surface| self.toplevels.get(surface))
            .map(|toplevel| toplevel.wl_surface().clone());
        if let Some(root) = root {
            self.hidden_window_stops_waiting(&root);
        }
        self.mark_layout_changed(Change::Animated);
        Ok(())
    }

    /// Gives floating `window` a size, as the command `SetFloatingSize` asks
    /// ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)):
    /// the layout asks it of the window's client once ([`Layout::set_floating_size`]), and the
    /// window is owed a configure at the next arrangement, sent even when it was asked that size
    /// already, so that its client has a configure to answer and its answer ends the ask. An
    /// `xdg_toplevel` records that configure as [`Toplevel::size_asked`]; an X11 window, told its
    /// rectangle again, takes its next commit as its answer. Refused as the layout refuses.
    ///
    /// [`Layout::set_floating_size`]: yuna_layout::Layout::set_floating_size
    pub(crate) fn set_floating_size(
        &mut self,
        window: WindowId,
        size: Size,
    ) -> Result<(), Refusal> {
        self.layout
            .set_floating_size(window, size)
            .map_err(refusal)?;
        if let Some(toplevel) = self
            .windows
            .get(&window)
            .and_then(|surface| self.toplevels.get_mut(surface))
        {
            toplevel.configure_owed = true;
        }
        self.mark_layout_changed(Change::Animated);
        Ok(())
    }

    /// Answers a mapped window's request with a configure: at the next arrangement if the layout
    /// took it, at once with the state it has if the layout refused it.
    pub(crate) fn answer_request(
        &mut self,
        root: &WlSurface,
        window: WindowId,
        outcome: Result<(), yuna_layout::LayoutError>,
    ) {
        match outcome {
            Ok(()) => {
                if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                    toplevel.configure_owed = true;
                }
                self.mark_layout_changed(Change::Animated);
            }
            Err(error) => {
                tracing::debug!(error = %refusal(error), window = window.0, "a request is refused");
                let Some(toplevel) = self.toplevels.get(&root.id()) else {
                    return;
                };
                match &toplevel.shell {
                    Shell::Xdg(surface) => {
                        surface.send_configure();
                        self.counters.configures += 1;
                    }
                    Shell::X11(x11) => {
                        let x11 = x11.clone();
                        self.x11_tell_state_again(&x11);
                    }
                }
            }
        }
    }

    /// Checks that the layout and the shell agree, for tests: each window Yuna gave an id holds
    /// it in the layout exactly while a live toplevel holds it, and the ids in order
    /// (`State::window_ids`) are those windows' alone; each output's workspaces hold
    /// only such windows; each toplevel Yuna keeps is alive and belongs to a client the display
    /// still serves; a toplevel with a window has a buffer the layout did not refuse, and a
    /// configured toplevel, or an X11 window X11 maps, with such a buffer has a window; the windows
    /// counted per client for the caps are those mapped; the refused windows counted waiting for
    /// frame callbacks are refused toplevels, at the times they hold, and every refused toplevel
    /// that waits for one is counted; what is kept of X11 menus agrees with them
    /// (`xwayland/menus.rs`). Says which rule is broken.
    pub(crate) fn check_windows(&self) -> Result<(), String> {
        let mut served = HashSet::new();
        self.display_handle
            .backend_handle()
            .with_all_clients(|client| {
                served.insert(client);
            });
        for (&window, surface) in &self.windows {
            let toplevel = self
                .toplevels
                .get(surface)
                .ok_or_else(|| format!("window {} has no toplevel", window.0))?;
            if toplevel.window != Some(window) {
                return Err(format!(
                    "window {}'s toplevel holds {:?}",
                    window.0, toplevel.window
                ));
            }
            if self.layout.seat_of_window(window).is_none() {
                return Err(format!("window {} is not in the layout", window.0));
            }
            if !self.window_ids.contains(&window) {
                return Err(format!("window {} is not among the ids in order", window.0));
            }
        }
        if self.window_ids.len() != self.windows.len() {
            return Err(format!(
                "{} ids in order for {} windows",
                self.window_ids.len(),
                self.windows.len()
            ));
        }
        for (surface, toplevel) in &self.toplevels {
            let alive = match &toplevel.shell {
                Shell::Xdg(xdg) => xdg.alive(),
                Shell::X11(x11) => x11.surface.is_alive(),
            };
            if !alive {
                return Err(format!("the toplevel of {surface} is dead"));
            }
            let client = toplevel.wl_surface().client().map(|client| client.id());
            if !client.is_some_and(|client| served.contains(&client)) {
                return Err(format!(
                    "the toplevel of {surface} belongs to a client the display ended"
                ));
            }
            if let Some(window) = toplevel.window
                && self.windows.get(&window) != Some(surface)
            {
                return Err(format!("{surface}'s window {} is not recorded", window.0));
            }
            // A toplevel made on a surface that kept the buffer of an earlier role object has
            // that buffer before its first configure: it maps at its next commit. An X11 window
            // is ready once X11 maps it, Yuna having managed it.
            let buffer = has_buffer(toplevel.wl_surface());
            let configured = match &toplevel.shell {
                Shell::Xdg(xdg) => xdg.is_initial_configure_sent(),
                Shell::X11(x11) => self.x11.is_mapped(x11),
            };
            let mapped = toplevel.window.is_some();
            let unmapped_wrongly = !mapped && buffer && configured && !toplevel.refused;
            if unmapped_wrongly || (mapped && (!buffer || toplevel.refused)) {
                return Err(format!(
                    "{surface} has a buffer: {buffer}, configured: {configured}, refused: {}, \
                     but its window is {:?}",
                    toplevel.refused, toplevel.window
                ));
            }
        }
        // The counts the caps read are the windows each client has mapped.
        let mut counted: HashMap<WindowOwner, usize> = HashMap::new();
        for toplevel in self.toplevels.values() {
            if let (Some(_), Some(owner)) = (toplevel.window, &toplevel.owner) {
                *counted.entry(owner.clone()).or_default() += 1;
            }
        }
        if counted != self.window_counts {
            return Err(format!(
                "the windows counted per client, {:?}, are not those mapped, {counted:?}",
                self.window_counts
            ));
        }
        let waiting = self
            .toplevels
            .values()
            .filter_map(|toplevel| Some((toplevel, toplevel.hidden_wait?)));
        if let Some((toplevel, _)) = waiting.clone().find(|(toplevel, _)| !toplevel.is_unseen()) {
            return Err(format!(
                "{} counts among the hidden windows waiting, but it is shown on {:?}, its window \
                 is {:?}, refused: {}",
                toplevel.wl_surface().id(),
                toplevel.shown_on,
                toplevel.window,
                toplevel.refused
            ));
        }
        // A minimised window gets no frame callback (ADR-0168).
        if let Some((toplevel, _)) = waiting
            .clone()
            .find(|(toplevel, _)| self.is_minimised(toplevel.wl_surface()))
        {
            return Err(format!(
                "{} counts among the hidden windows waiting, but it is minimised",
                toplevel.wl_surface().id()
            ));
        }
        if !self.hidden_frames.holds(waiting.map(|(_, wait)| wait)) {
            return Err(
                "the hidden windows counted waiting are not the toplevels that hold a wait"
                    .to_owned(),
            );
        }
        // Nothing else sends a hidden window's frame callbacks: one not counted waits for ever,
        // unless it is minimised, which waits for nothing. A mapped window's commit while an
        // arrangement waits leaves it to the arrangement, which comes while an output is left.
        let arrangement_comes = self.layout_dirty && !self.outputs.is_empty();
        if let Some(toplevel) = self.toplevels.values().find(|toplevel| {
            toplevel.is_unseen()
                && (toplevel.refused || !arrangement_comes)
                && toplevel.hidden_wait.is_none()
                && !self.is_minimised(toplevel.wl_surface())
                && waits_for_frame(&self.window_trees(toplevel.wl_surface()))
        }) {
            return Err(format!(
                "{} is hidden and waits for frame callbacks, but is not counted waiting",
                toplevel.wl_surface().id()
            ));
        }
        self.x11.check_menus()?;
        let given = (1..self.next_window_id).map(WindowId);
        let listed = self
            .outputs
            .iter()
            .filter_map(|output| self.layout.workspaces(output.id).ok())
            .flatten()
            .flat_map(|workspace| workspace.windows);
        for window in given.chain(listed) {
            if self.layout.seat_of_window(window).is_some() && !self.windows.contains_key(&window) {
                return Err(format!(
                    "the layout holds window {}, which no toplevel has",
                    window.0
                ));
            }
        }
        Ok(())
    }

    /// Answers a request made before the window is mapped: after its first configure, with a new
    /// one that carries what it asked; before, the first configure will.
    fn answer_before_mapping(&mut self, root: &WlSurface) {
        let opened = self
            .toplevels
            .get(&root.id())
            .and_then(Toplevel::xdg)
            .is_some_and(ToplevelSurface::is_initial_configure_sent);
        if opened {
            self.send_opening_configure(root);
        }
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    /// Its title is read where windows are described; this marks that it may have changed. A
    /// window not yet mapped is read as it opens.
    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_of(&surface) {
            self.events.window_texts_changed(window);
        }
    }

    /// As [`XdgShellHandler::title_changed`], for its application id.
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_of(&surface) {
            self.events.window_texts_changed(window);
        }
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let id = surface.wl_surface().id();
        // A second toplevel would replace Yuna's record of the first, whose window would then
        // stay in the layout for ever.
        if self.toplevels.contains_key(&id) {
            refuse_second_role(surface.xdg_toplevel());
            return;
        }
        // Smithay makes a toplevel on an `xdg_surface` whose surface its client destroyed: there
        // is nothing to show, and a record of it would outlive the surface.
        if !surface.wl_surface().is_alive() {
            tracing::debug!("a toplevel on a destroyed surface is ignored");
            return;
        }
        // The configure waits for the initial commit, where the client's limits are known.
        self.toplevels
            .insert(id, Toplevel::new(Shell::Xdg(surface)));
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        // A second toplevel Yuna refused is not the one it keeps for the surface.
        let kept = self
            .toplevels
            .get(&surface.wl_surface().id())
            .and_then(Toplevel::xdg)
            .is_some_and(|kept| kept.xdg_toplevel() == surface.xdg_toplevel());
        if kept {
            self.toplevel_gone(surface.wl_surface());
            // What it asked before is not its surface's next window's.
            self.apply_waiting(surface.wl_surface());
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.popup_created(surface, positioner);
    }

    fn grab(&mut self, surface: PopupSurface, seat: wl_seat::WlSeat, serial: Serial) {
        self.popup_grab_requested(surface, seat, serial);
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.popup_reposition_requested(surface, positioner, token);
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.popup_gone(surface.wl_surface());
        self.apply_waiting(surface.wl_surface());
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<wl_output::WlOutput>,
    ) {
        self.request_fullscreen(&surface, true);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        self.request_fullscreen(&surface, false);
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_full_width(&surface, true);
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        self.request_minimise(surface.wl_surface());
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.request_full_width(&surface, false);
    }
}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.decorate_on_server_side(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        self.decorate_on_server_side(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.decorate_on_server_side(&toplevel);
    }

    /// Nothing to undo: Yuna draws no decorations in either mode (ADR-0024), and a client that
    /// destroys its decoration object draws its own from then on.
    fn decoration_destroyed(&mut self, _toplevel: ToplevelSurface) {}
}

#[cfg(test)]
mod tests;
