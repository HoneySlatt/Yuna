//! The frame loop ([ADR-0023](../../../docs/adr/0023-frames-presentation-and-the-clock.md),
//! [ADR-0031](../../../docs/adr/0031-frames-drawn-ahead-of-their-boundary.md)), and motion in it
//! ([ADR-0054](../../../docs/adr/0054-motion-sampled-at-presentation-drawn-apart-from-told.md)).
//!
//! A commit of a surface shown on an output, or a change of the layout, arms that output's next
//! refresh; so does a refresh while the output's motion runs; nothing is armed otherwise. The
//! refresh is due at once when the output is idle: no frame waits for its refresh, and one could
//! begin now: at a fixed rate, the boundary after its last refresh has passed; under VRR, the
//! panel can start a refresh a vertical blank from now, and, with nothing new to draw, a shortest
//! refresh after the last one
//! ([ADR-0051](../../../docs/adr/0051-emulated-vrr-as-the-monitors-traces-showed.md)).
//! Otherwise it is due at the refresh it can reach minus the output's *lead*, so that its
//! drawing ends before that refresh: at a fixed rate, the first boundary after its last refresh
//! whose time minus the lead is not yet past, and, while its motion runs, after the boundary its
//! last frame sampled (step 2 below). The lead is the longest drawing of the last
//! [`DRAWING_WINDOW`], each at least [`DRAWING_FLOOR`], plus [`LEAD_MARGIN`], at most one period;
//! a drawing is timed from its deadline to its end.
//!
//! At the refresh, in order:
//!
//! 1. If the layout changed, it is handed to the motion (`yuna_motion::Motion::update`, which
//!    arranges each output for itself), then arranged again for every output, as an animated
//!    change or, after an output or a seat was
//!    removed, one instant for that seat's outputs alone, so that one seat's outputs coming and
//!    going never cut another seat's motion short
//!    ([ADR-0015](../../../docs/adr/0015-agents-workspaces.md)); an output added starts at rest.
//!    The windows are told their sizes and states.
//! 2. The motion gives the output's frame at the time it is presented when on time: the boundary
//!    the refresh aims at; for a refresh due at once, the boundary its drawing reaches if it takes
//!    as long as the output's longest drawing of the last [`DRAWING_WINDOW`], or after rest its
//!    last one, at most one period, without the lead's floor and margin: on the manual clock with
//!    no draw hook, the first boundary at or after now. While the output's motion runs, each
//!    refresh samples a later time than the output's last frame did, at a fixed rate the
//!    boundary after at least, so that the motion never steps back: a frame drawn at once whose
//!    drawing ended sooner than predicted shows before the boundary it sampled, and at a fixed
//!    rate that boundary shows it again. Each window is drawn at its rectangle and alpha then;
//!    with animations off, or at rest, that is the arrangement. The output is drawn if anything on
//!    it is damaged, and keeps what it drew, which captures cut.
//! 3. The windows it shows, and those it tells they are visible, get their frame callbacks. The
//!    presentation feedback of those it shows is taken and held until the boundary the frame is
//!    presented at: the one it aimed at if its drawing ended by then, else the first after. It is
//!    sent at that boundary, through a deadline of its own. The captures that waited for the
//!    refresh are copied after its drawing (`capture.rs`).
//! 4. While the motion is not over at the boundary sampled, the next refresh is armed as for
//!    something new, whether this one drew, found nothing changed or failed: the last frame is
//!    the arrangement, and then nothing is armed. Under VRR, a refresh of the motion that found
//!    nothing changed shows its frame again, so that the panel refreshes where the loop counts
//!    a refresh and the motion keeps the shortest refresh.
//!
//! What a client is told follows its place, not its drawn rectangle: a window is told it is
//! visible, `enter` and full-rate callbacks, when its place comes onto the output, at an
//! arrangement; it stays told while the motion draws it, and is told it is hidden only at the
//! refresh where its output's motion ends, if its place is then off the output. A window that
//! only passes through the view is drawn and called back, never told. So each window gets at most
//! one such change per operation, never one per frame.
//!
//! What follows what is drawn, hit tests, the pointer's focus and MCP's `windows`, reads an
//! output's motion now, or at the time its last frame sampled if that is later
//! (`VirtualOutput::motion_read_at`): never a motion that frame drew past. Once the refresh that
//! sampled a motion's end has run, they read the output at rest, as that frame shows it, though
//! the clock has not reached that end.
//!
//! A window shown on no output is hidden: it is told `suspended`, its content updates are
//! discarded, and its frame callbacks go out at most once a second, through one deadline armed
//! only while such a window waits for one. A window the layout refused to open is treated the
//! same way, so that its client never waits for ever. A minimised window is hidden too, but gets
//! no frame callback at all until it comes back: its client asked to disappear
//! ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
//!
//! A window's popups go with it: drawn just above it, at its rectangle and alpha, called back,
//! reported presented or discarded, and entering or leaving outputs with its own surfaces.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
use smithay::desktop::utils::{
    OutputPresentationFeedback, SurfacePresentationFeedback,
    take_presentation_feedback_surface_tree, with_surfaces_surface_tree,
};
use smithay::utils::{Monotonic, SERIAL_COUNTER};
use smithay::wayland::compositor::{
    SurfaceAttributes, SurfaceData, TraversalAction, with_surface_tree_downward,
};
use smithay::wayland::presentation::PresentationFeedbackCachedState;
use wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
use wayland_server::Resource;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_layout::Placed;
use yuna_motion::{Change, Drawn};
use yuna_types::{FrameId, OutputId, SeatId, WindowId};

use crate::capture::Failure;
use crate::clock::Deadline;
use crate::command::refusal;
use crate::frame_record::{FrameOutcome, FrameRecord};
use crate::output::{RefreshAt, VirtualOutput};
use crate::popups::window_surface_trees;
use crate::render;
use crate::rest::{Causes, DrawCause, Source, Wake};
use crate::seats::seat_of_surface;
use crate::shell::Told;
use crate::state::State;
use crate::xwayland::ShownMenus;

/// The later of two refreshes, by number.
fn later(a: RefreshAt, b: RefreshAt) -> RefreshAt {
    if b.seq > a.seq { b } else { a }
}

/// The shortest time between two frame callbacks of a hidden window.
pub const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

/// How long a drawing counts in its output's lead after it ended.
pub const DRAWING_WINDOW: Duration = Duration::from_millis(500);

/// The least a drawing counts in its output's lead, KWin's: power states of a CPU or a GPU may
/// slow the next drawing ([ADR-0031](../../../docs/adr/0031-frames-drawn-ahead-of-their-boundary.md)).
pub const DRAWING_FLOOR: Duration = Duration::from_millis(2);

/// What the lead keeps beyond the longest recent drawing, KWin's.
pub const LEAD_MARGIN: Duration = Duration::from_millis(1);

impl State {
    /// Marks the layout changed: every output arranges it again at its next refresh, a change of
    /// the layout among its causes. The changes made until then combine ([`Change::and`]): one
    /// that must show at once on some outputs ends their motions at that arrangement, however
    /// many animated changes come with it.
    pub(crate) fn mark_layout_changed(&mut self, change: Change) {
        self.mark_layout_dirty(change, Some(DrawCause::LayoutChange));
    }

    /// Marks the layout changed by a window its first buffer opened, as
    /// [`State::mark_layout_changed`] does, but with no cause: the frame that first shows the
    /// window has its client's commit for cause, which the arrangement notes on that frame's
    /// output alone ([`Toplevel::opening`](crate::shell::Toplevel)).
    pub(crate) fn mark_window_opened(&mut self, change: Change) {
        self.mark_layout_dirty(change, None);
    }

    fn mark_layout_dirty(&mut self, change: Change, cause: Option<DrawCause>) {
        self.layout_dirty = true;
        self.events.focus_may_have_moved();
        self.layout_change = std::mem::take(&mut self.layout_change).and(change);
        let ids: Vec<OutputId> = self.outputs.iter().map(|o| o.id).collect();
        for id in ids {
            if let Some(index) = self.output_index(id) {
                let output = &mut self.outputs[index];
                output.content_pending = true;
                if let Some(cause) = cause {
                    output.draw_causes.note(cause);
                }
            }
            self.arm_refresh(id);
        }
    }

    /// Arms `output`'s next refresh for something new to draw, `cause`: under VRR, unpaced, and
    /// sooner than a refresh armed already for nothing new.
    pub(crate) fn schedule_refresh_for_content(&mut self, output: OutputId, cause: DrawCause) {
        if let Some(index) = self.output_index(output) {
            self.outputs[index].content_pending = true;
        }
        self.schedule_refresh(output, cause);
    }

    /// Notes `cause` among the causes of `output`'s next frame (`rest.rs`), whose refresh is
    /// armed already.
    pub(crate) fn note_draw_cause(&mut self, output: OutputId, cause: DrawCause) {
        if let Some(index) = self.output_index(output) {
            self.outputs[index].draw_causes.note(cause);
        }
    }

    /// Arms `output`'s next refresh for `cause`, which is among the next frame's causes: see
    /// [`State::arm_refresh`].
    pub(crate) fn schedule_refresh(&mut self, output: OutputId, cause: DrawCause) {
        self.note_draw_cause(output, cause);
        self.arm_refresh(output);
    }

    /// Arms `output`'s next refresh, unless it is armed already: at once when the output is idle,
    /// else at the boundary it aims at minus its lead. See the module's documentation. Under VRR,
    /// a refresh armed for nothing new is paced; something new that comes before it arms it
    /// again, sooner. A refresh armed when none was takes a new [`FrameId`]; aimed again, it
    /// keeps it. Its causes are noted apart: a commit that brought nothing new arms the refresh
    /// that calls its client back, but is no cause of what that frame shows.
    pub(crate) fn arm_refresh(&mut self, output: OutputId) {
        let deadline = Deadline::Refresh(output);
        let now = self.clock.now();
        let Some(index) = self.output_index(output) else {
            return;
        };
        let output = &mut self.outputs[index];
        let paced = !output.content_pending || output.content_misses >= 2;
        // At a fixed rate nothing is paced: a refresh armed stands, as before VRR.
        let variable = output.timing.is_variable();
        if self.clock.is_armed(deadline) && (!variable || paced || output.armed_for_content) {
            return;
        }
        // While its motion runs, a frame is ready no sooner than just after the time its last
        // frame sampled, so that it samples a later refresh and the motion never steps back:
        // that frame, if drawn at once and faster than predicted, showed before the refresh it
        // sampled (ADR-0054). At rest, the frame is the arrangement whatever the time it
        // samples: a client's frames keep the soonest refresh they can reach.
        let ready_after = if output.in_motion {
            output.sampled_at.saturating_add(Duration::from_nanos(1))
        } else {
            Duration::ZERO
        };
        let period = output.mode.period();
        // At a fixed rate, the boundary after its last refresh has passed; under VRR, the panel
        // may start a refresh now: no frame waits for its own.
        let idle = output.timing.is_idle(now, output.last_refresh, paced);
        let (at, aimed, sampled) = if idle {
            // Drawn at once, a frame is shown at the first refresh after its drawing ends: its
            // motion is sampled there, its drawing predicted from the output's recent ones. Not
            // the lead, whose floor and margin keep a deadline safe rather than predict: a frame
            // shown before the refresh it sampled leaves that refresh nothing new to show.
            let drawing = output.drawings.expected(now, period);
            let ready = now.saturating_add(drawing).max(ready_after);
            (
                now,
                output.timing.reachable(now, output.last_refresh, paced),
                output.timing.reachable(ready, output.last_refresh, paced),
            )
        } else {
            let lead = output.drawings.lead(now, period);
            let ready = now.saturating_add(lead).max(ready_after);
            let ready = output.timing.reachable(ready, output.last_refresh, paced);
            (ready.at.saturating_sub(lead), ready, ready)
        };
        if self.clock.is_armed(deadline) && output.armed_at <= at {
            // The refresh armed for nothing new comes first already: it draws the new content.
            output.armed_for_content = true;
            return;
        }
        output.armed_for_content = !paced;
        output.armed_refresh = aimed;
        output.armed_sample_at = sampled.at;
        output.armed_at = at;
        output.armed_at_once = idle;
        // A refresh armed anew is a new frame; one aimed again keeps its id (ADR-0155).
        if !self.clock.is_armed(deadline) {
            output.frame = FrameId(self.next_frame_id);
            output.frame_armed_at = now;
            self.next_frame_id += 1;
        }
        self.clock.arm(deadline, at);
    }

    /// What a commit of `surface`, in the toplevel of `root`, arms: its output's next refresh
    /// when the window is shown; when no output shows it, its content update is discarded and
    /// its frame callbacks wait for the hidden windows' deadline. While the layout waits to be
    /// arranged, every output is armed already, and the arrangement decides for mapped windows.
    /// A synchronised subsurface applied ahead of the surface committed only enters the window's
    /// output: the call for the surface committed arms what the whole commit needs
    /// ([`Committing`](crate::state::Committing)).
    pub(crate) fn schedule_for_commit(&mut self, root: &WlSurface, surface: &WlSurface) {
        let Some(toplevel) = self.toplevels.get(&root.id()) else {
            return;
        };
        let (mapped, shown_on, unseen) = (
            toplevel.window.is_some(),
            toplevel.shown_on,
            toplevel.is_unseen(),
        );
        if let Some(index) = shown_on.and_then(|output| self.output_index(output)) {
            // A subsurface committed for the first time enters its window's output, even when
            // the layout waits: an arrangement that keeps the window there sends no `enter`.
            self.outputs[index].output.enter(surface);
        }
        if self.ahead_of_committed_surface(surface) {
            return;
        }
        // A commit is a cause of the frame that shows it only when it brought something new.
        let content = std::mem::take(&mut self.committed_content);
        let cause = DrawCause::Commit(self.committing_client);
        if mapped && self.layout_dirty && !self.outputs.is_empty() {
            // The arrangement arms every output; the commit is among its own output's causes. With
            // no output, no arrangement comes: a hidden window waits below.
            if let Some(output) = shown_on
                && content
            {
                self.note_draw_cause(output, cause);
            }
            return;
        }
        if let Some(output) = shown_on {
            if content {
                self.schedule_refresh_for_content(output, cause);
            } else {
                self.arm_refresh(output);
            }
        } else if unseen {
            let trees = self.window_trees(root);
            discard_presentation_feedback(&trees);
            if waits_for_frame(&trees) && !self.is_minimised(root) {
                self.hidden_window_waits(root);
            }
        }
    }

    /// Whether the toplevel of `root` is a minimised window: hidden, it gets no frame callbacks
    /// at all, not even at the hidden windows' rate, until it comes back
    /// ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
    pub(crate) fn is_minimised(&self, root: &WlSurface) -> bool {
        self.toplevels
            .get(&root.id())
            .and_then(|toplevel| toplevel.window)
            .is_some_and(|window| self.layout.is_minimised(window))
    }

    /// The toplevel of `root` has just been hidden by an arrangement, or refused by the layout or
    /// a cap on windows (`State::map`): if it waits for frame callbacks, it counts among the
    /// hidden windows waiting, unless it is minimised, which waits for nothing. A refusal may come
    /// outside any commit: an X11 window whose surface committed before Yuna read its serial
    /// opens when the serial pairs them
    /// (`xwayland/windows.rs`). Nothing else would then send its callbacks, and Xwayland, which
    /// waits for them, would never draw it again.
    pub(crate) fn hidden_window_may_wait(&mut self, root: &WlSurface) {
        if self.is_minimised(root) {
            self.hidden_window_stops_waiting(root);
            return;
        }
        // One waiting already has its deadline armed: its trees need no walk again.
        let waiting = self
            .toplevels
            .get(&root.id())
            .is_none_or(|toplevel| toplevel.hidden_wait.is_some());
        if !waiting && waits_for_frame(&self.window_trees(root)) {
            self.hidden_window_waits(root);
        }
    }

    /// The toplevel of `root`, which no output shows, waits for frame callbacks: it counts among
    /// the hidden windows waiting ([`HiddenFrames`]), due a [`HIDDEN_FRAME_INTERVAL`] after its
    /// last ones, unless it counts already; the hidden windows' deadline is armed for it, unless
    /// armed sooner already. One window's commit costs no walk of every window, which thousands
    /// of refused windows committing would make quadratic.
    fn hidden_window_waits(&mut self, root: &WlSurface) {
        let now = self.clock.now();
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        if toplevel.hidden_wait.is_some() {
            return;
        }
        let due = hidden_frame_due(toplevel.last_frame_sent, now);
        toplevel.hidden_wait = Some(self.hidden_frames.add(due, root.clone()));
        self.clock.arm(Deadline::HiddenFrames, due);
    }

    /// The toplevel of `root` no longer counts among the hidden windows waiting for frame
    /// callbacks: an output shows it, it is neither mapped nor refused any more, or it is gone.
    pub(crate) fn hidden_window_stops_waiting(&mut self, root: &WlSurface) {
        let wait = self
            .toplevels
            .get_mut(&root.id())
            .and_then(|toplevel| toplevel.hidden_wait.take());
        if let Some(wait) = wait {
            self.hidden_frames.remove(wait);
        }
    }

    /// Arms the hidden windows' deadline for an X11 menu no output shows, whose surface was last
    /// called back at `last_frame_sent`: at its due time, unless armed sooner already.
    pub(crate) fn arm_hidden_frame(&mut self, last_frame_sent: Option<Duration>) {
        let due = hidden_frame_due(last_frame_sent, self.clock.now());
        self.clock.arm(Deadline::HiddenFrames, due);
    }

    /// What the rest auditor names a wake of the clock's timer for `deadline`: an output's
    /// refresh and presentation by the output's seat.
    pub(crate) fn wake_for(&self, deadline: Deadline) -> Wake {
        let of_output = |source: Source, output: OutputId| match self.output_index(output) {
            Some(index) => Wake::of_seat(source, self.outputs[index].seat),
            None => Wake::of(source),
        };
        match deadline {
            Deadline::Refresh(output) => of_output(Source::ClockRefresh, output),
            Deadline::Presentation(output) => of_output(Source::ClockPresentation, output),
            Deadline::HiddenFrames => Wake::of(Source::ClockHiddenFrames),
            Deadline::X11Answers => Wake::of(Source::ClockX11Answers),
            Deadline::Drags => Wake::of(Source::ClockDrags),
            Deadline::X11Manager(seat) => Wake::of_seat(Source::ClockX11Manager, seat),
        }
    }

    /// Runs a deadline that came due.
    pub(crate) fn fire(&mut self, deadline: Deadline) {
        match deadline {
            Deadline::Refresh(output) => self.refresh(output),
            Deadline::Presentation(output) => self.send_presentations(output),
            Deadline::HiddenFrames => self.send_hidden_frames(),
            Deadline::X11Answers => self.x11_answers_due(),
            Deadline::Drags => self.drags_due(),
            // Yuna's state holds no manager: the advance's end sends it the time it reaches,
            // this limit or past it (`Xwayland::send_commands`).
            Deadline::X11Manager(_) => {}
        }
    }

    /// An output's refresh. See the module's documentation.
    fn refresh(&mut self, output: OutputId) {
        // Read first: an arrangement that changes the layout arms every output, this one too, its
        // deadline taken already, and would overwrite what this refresh was armed with.
        let running = self
            .output_index(output)
            .map(|index| Running::take(&mut self.outputs[index]));
        if self.layout_dirty {
            self.arrange();
        }
        let (Some(running), Some(index)) = (running, self.output_index(output)) else {
            return;
        };
        let frame = self.motion.frame(output, running.sample_at);
        self.draw_and_present(index, frame.windows, running);
        let Some(index) = self.output_index(output) else {
            return;
        };
        // The frame the buffer holds: a failed drawing leaves the one before.
        let held = self.outputs[index].sampled_at;
        if self.motion.end(output, held).is_some() {
            // The next boundary has a frame of its own, whether this one drew, found nothing
            // changed or failed: a motion never stops short of its end, and a failed drawing of
            // its last frame is drawn again.
            self.outputs[index].in_motion = true;
            self.schedule_refresh_for_content(output, DrawCause::Motion);
        } else if std::mem::take(&mut self.outputs[index].in_motion) {
            self.tell_motion_ended(output, held);
        }
    }

    /// Draws output `index`'s frame, `drawn` as the motion gives it, if anything on it is
    /// damaged; calls back the surfaces it shows or tells they are visible; holds their
    /// presentation feedback until the frame's boundary; and copies the captures that waited.
    fn draw_and_present(&mut self, index: usize, drawn: Vec<Drawn>, running: Running) {
        let output_id = self.outputs[index].id;
        // What waited is drawn now, or found unchanged.
        self.outputs[index].content_pending = false;
        let output_rect = self.outputs[index].rect;
        let shown: Vec<Drawn> = drawn
            .iter()
            .filter(|window| window.rect.overlaps(&output_rect))
            .copied()
            .collect();
        let menus = self.x11_shown_menus(&self.outputs[index]);
        // What this frame shows; a cause noted from here on is the next frame's.
        let causes = self.outputs[index].draw_causes.take();
        let drawing = self.draw(index, &shown, &menus);
        if matches!(drawing, Drawing::Drawn { .. }) {
            self.rest.frame_drawn(self.outputs[index].seat, &causes);
        }
        let frame_causes = causes.causes();
        self.outputs[index].draw_causes.recycle(causes);
        // Readers follow what the buffer holds: a failed drawing leaves the frame before.
        if !matches!(drawing, Drawing::Failed) {
            self.outputs[index].drawn = drawn;
            self.outputs[index].sampled_at = running.sample_at;
        }
        let now = self.clock.now();
        for window in self.called_back(index, &shown) {
            if let Some(root) = self.root_of(window) {
                self.send_frames(&root, now);
            }
        }
        for lone in &menus.lone {
            let sent = send_frame_callbacks(std::slice::from_ref(&lone.surface), now);
            if sent > 0 {
                self.counters.frame_callbacks += sent;
                self.x11_menu_called_back(&lone.surface, now);
            }
        }
        let drew = matches!(drawing, Drawing::Drawn { .. });
        let misses = &mut self.outputs[index].content_misses;
        *misses = match (drew, running.for_content) {
            (true, _) => 0,
            (false, true) => misses.saturating_add(1),
            (false, false) => *misses,
        };
        let output = &mut self.outputs[index];
        let aimed = running.aimed;
        let presented = match drawing {
            Drawing::Drawn { started, damaged } => {
                let took = now.saturating_sub(running.ran);
                output.drawings.record(now, took);
                // When the drawing could first show, and never before the refresh it aimed at.
                let presented = output.timing.present(now, aimed, output.last_refresh);
                tracing::debug!(
                    output = output.id.0,
                    elements = shown.len(),
                    damaged_rectangles = damaged,
                    took_us = started.elapsed().as_micros(),
                    lead_us = aimed.at.saturating_sub(running.ran).as_micros(),
                    at_once = running.at_once,
                    frame = running.frame.0,
                    causes = %frame_causes,
                    boundary = aimed.seq,
                    presented = presented.seq,
                    presented_at_us = presented.at.as_micros() as u64,
                    "frame drawn"
                );
                presented
            }
            // While a motion runs, a VRR panel is shown the same frame again, so that it refreshes
            // where this refresh is counted and keeps the motion's pace: shown nothing, it would
            // show the next frame sooner than a shortest refresh after this one, and after a few
            // such refreshes insert its own below its range.
            Drawing::Unchanged if output.in_motion && output.timing.is_variable() => {
                output.timing.present(now, aimed, output.last_refresh)
            }
            // Nothing new to show: content updates show with the frame this refresh aimed at.
            Drawing::Unchanged => aimed,
            Drawing::Failed => {
                output.last_refresh = later(output.last_refresh, aimed);
                for drawn in &shown {
                    if let Some(root) = self.root_of(drawn.window) {
                        discard_presentation_feedback(&self.window_trees(&root));
                    }
                }
                let lone: Vec<WlSurface> =
                    menus.lone.iter().map(|lone| lone.surface.clone()).collect();
                discard_presentation_feedback(&lone);
                self.fail_captures(output_id, "its frame could not be drawn", Failure::ForNow);
                self.record_frame(
                    index,
                    &running,
                    FrameOutcome::Failed,
                    frame_causes,
                    None,
                    now,
                );
                return;
            }
        };
        let outcome = if drew {
            FrameOutcome::Drawn
        } else {
            FrameOutcome::Unchanged
        };
        self.record_frame(index, &running, outcome, frame_causes, Some(presented), now);
        let output = &mut self.outputs[index];
        output.last_refresh = later(output.last_refresh, presented);
        // The frame shown from `presented` on is in the buffer now: the captures that waited.
        self.copy_captures(output_id, drew, presented);
        let output = &mut self.outputs[index];
        let smithay_output = output.output.clone();
        let mut feedback = OutputPresentationFeedback::new(&smithay_output);
        let mut any = false;
        let mut trees: Vec<WlSurface> = shown
            .iter()
            .filter_map(|drawn| self.root_of(drawn.window))
            .flat_map(|root| self.window_trees(&root))
            .collect();
        trees.extend(menus.lone.iter().map(|lone| lone.surface.clone()));
        for tree in &trees {
            take_presentation_feedback_surface_tree(
                tree,
                &mut feedback,
                |_, _| Some(smithay_output.clone()),
                |_, states| {
                    any |= has_presentation_feedback(states);
                    Kind::empty()
                },
            );
        }
        // Nothing to tell: no deadline, so that a frame nobody asked feedback for wakes nothing.
        if !any {
            return;
        }
        let output = &mut self.outputs[index];
        output.held_feedback.push((presented, feedback));
        self.clock
            .arm(Deadline::Presentation(output.id), presented.at);
    }

    /// Records output `index`'s frame in its seat's record, its refresh, `running`, having ended
    /// at `now` with `outcome`, for `causes`, its frame shown from `presented`: the inputs and
    /// commits its seat recorded since the output's frame before (`frame_record.rs`). A constant
    /// cost, written in place.
    fn record_frame(
        &mut self,
        index: usize,
        running: &Running,
        outcome: FrameOutcome,
        causes: Causes,
        presented: Option<RefreshAt>,
        now: Duration,
    ) {
        let output = &mut self.outputs[index];
        let Some(seat) = self.seats.iter_mut().find(|seat| seat.id == output.seat) else {
            return;
        };
        let (inputs_end, commits_end) = (seat.record.next_input(), seat.record.next_commit());
        output.frames_recorded += 1;
        seat.record.frame(FrameRecord {
            id: running.frame,
            output: output.id,
            number: output.frames_recorded,
            outcome,
            causes,
            inputs: std::mem::replace(&mut output.inputs_from, inputs_end)..inputs_end,
            commits: std::mem::replace(&mut output.commits_from, commits_end)..commits_end,
            armed: running.armed,
            ran: running.ran,
            sampled: running.sample_at,
            drawn: (outcome == FrameOutcome::Drawn).then_some(now),
            aimed: running.aimed,
            presented,
        });
    }

    /// An output's presentation deadline: the feedback held for each boundary now reached is
    /// sent, presented at that boundary; the deadline is armed again for the next one held.
    fn send_presentations(&mut self, output: OutputId) {
        let now = self.clock.now();
        let Some(index) = self.output_index(output) else {
            return;
        };
        let VirtualOutput {
            timing,
            held_feedback,
            mode,
            ..
        } = &mut self.outputs[index];
        let refresh = timing.refresh(mode.period());
        let mut next = None;
        held_feedback.retain_mut(|(presented, feedback)| {
            let at = presented.at;
            if at > now {
                next = Some(next.map_or(at, |next: Duration| next.min(at)));
                return true;
            }
            feedback.presented::<Duration, Monotonic>(at, refresh, presented.seq, Kind::Vsync);
            false
        });
        if let Some(at) = next {
            self.clock.arm(Deadline::Presentation(output), at);
        }
    }

    /// Draws output `index`, which shows `shown` and the X11 menus `menus`, if anything on it is
    /// damaged.
    fn draw(&mut self, index: usize, shown: &[Drawn], menus: &ShownMenus) -> Drawing {
        // From here, so that a frame's time includes the import of its clients' buffers, which
        // Smithay does while it builds their elements: a `wl_shm` buffer is copied then.
        let started = Instant::now();
        let output = &self.outputs[index];
        let mut elements = Vec::new();
        // Menus over no window are over every window.
        for lone in &menus.lone {
            elements.extend(render::x11_menu_element(
                &mut self.renderer,
                &lone.surface,
                lone.corner,
                lone.x11_scale,
                1.0,
                output,
            ));
        }
        // The motion gives windows bottom to top; the renderer takes them front to back.
        for drawn in shown.iter().rev() {
            let Some(toplevel) = self
                .windows
                .get(&drawn.window)
                .and_then(|id| self.toplevels.get(id))
            else {
                continue;
            };
            // Within 0 and 1 already; a renderer's alpha is an `f32`.
            let alpha = drawn.alpha as f32;
            if let Some(x11) = toplevel.x11() {
                let geometry_offset = self.x11.geometry_offset(x11);
                // A window's menus are in front of it, behind the windows over it, and go with
                // it, as popups do.
                let corner =
                    render::x11_surface_corner(geometry_offset, drawn.rect, x11.scale, output);
                for menu in menus.with(drawn.window) {
                    elements.extend(render::x11_menu_element(
                        &mut self.renderer,
                        &menu.surface,
                        render::x11_offset_on(corner, menu.offset, x11.scale, output),
                        x11.scale,
                        alpha,
                        output,
                    ));
                }
                elements.extend(render::x11_window_element(
                    &mut self.renderer,
                    &x11.surface,
                    geometry_offset,
                    drawn.rect,
                    x11.scale,
                    alpha,
                    output,
                ));
                continue;
            }
            // A window's popups are in front of it, behind the windows over it, and go with it.
            elements.extend(render::popup_elements(
                &mut self.renderer,
                toplevel.wl_surface(),
                drawn.rect,
                alpha,
                output,
            ));
            elements.extend(render::window_elements(
                &mut self.renderer,
                toplevel.wl_surface(),
                toplevel.geometry,
                drawn.rect,
                alpha,
                output,
            ));
        }
        let output = &mut self.outputs[index];
        let drawing = render::draw(&mut self.renderer, output, &elements);
        self.check_scene(index, (shown, menus), &elements, &drawing);
        let drawing = match drawing {
            Ok(Some(damaged)) => {
                self.counters.frames_drawn += 1;
                self.outputs[index].drawn_frames += 1;
                if let Some(hook) = &mut self.draw_hook {
                    hook(&mut self.clock);
                }
                Drawing::Drawn { started, damaged }
            }
            Ok(None) => Drawing::Unchanged,
            Err(error) => {
                let now = self.clock.now();
                let output = &mut self.outputs[index];
                if let Some(not_logged) = output.failed_drawings.failed(now) {
                    tracing::warn!(
                        %error,
                        output = output.id.0,
                        failed_since_last_line = not_logged,
                        "a frame could not be drawn"
                    );
                }
                return Drawing::Failed;
            }
        };
        let output = &mut self.outputs[index];
        if let Some(failed) = output.failed_drawings.drew() {
            tracing::info!(output = output.id.0, failed, "frames are drawn again");
        }
        drawing
    }

    /// The windows output `index` calls back at its refresh, at full rate: those its frame
    /// shows, bottom to top, then those it tells they are visible that the frame does not show
    /// yet ([ADR-0054](../../../docs/adr/0054-motion-sampled-at-presentation-drawn-apart-from-told.md)).
    fn called_back(&self, index: usize, shown: &[Drawn]) -> Vec<WindowId> {
        let on_frame: HashSet<WindowId> = shown.iter().map(|drawn| drawn.window).collect();
        let not_on_frame = self.outputs[index]
            .told
            .iter()
            .filter(|window| !on_frame.contains(window));
        shown
            .iter()
            .map(|drawn| drawn.window)
            .chain(not_on_frame.copied())
            .collect()
    }

    fn root_of(&self, window: WindowId) -> Option<WlSurface> {
        self.windows
            .get(&window)
            .and_then(|id| self.toplevels.get(id))
            .map(|toplevel| toplevel.wl_surface().clone())
    }

    /// Sends the frame callbacks the surfaces of the toplevel of `root` wait for, stamped `now`.
    fn send_frames(&mut self, root: &WlSurface, now: Duration) {
        let sent = send_frame_callbacks(&self.window_trees(root), now);
        if sent > 0 {
            self.counters.frame_callbacks += sent;
            if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                toplevel.last_frame_sent = Some(now);
            }
        }
    }

    /// Arranges every output, turns what moved into motion, tells each window its size and
    /// states, and moves each between shown and hidden.
    pub(crate) fn arrange(&mut self) {
        self.layout_dirty = false;
        let change = std::mem::take(&mut self.layout_change);
        let now = self.clock.now();
        self.motion.update(&self.layout, now, change);
        for output in &mut self.outputs {
            let placed = self.layout.arrange(output.id).unwrap_or_else(|error| {
                tracing::warn!(error = %refusal(error), output = output.id.0, "the layout has no such output");
                Vec::new()
            });
            let before = std::mem::replace(&mut output.placed, placed);
            self.events.arranged(output.id, &before, &output.placed);
            output.told = self.motion.told_visible(output.id, now);
            output.in_motion = self.motion.end(output.id, now).is_some();
        }
        self.tell_windows();
        self.focus_keyboard();
        self.clear_urgency_of_focused();
        self.arm_hidden_frames();
        // Windows may have moved to another output, with other colours.
        self.update_preferred_descriptions();
    }

    /// The refresh where `output`'s motion ended, its last frame sampled at `at`: the windows it
    /// told while it moved are told what their places say now, once, and its seat's pointer, if
    /// on it, is put on what is under it now that windows stopped, as hit tests read the output
    /// from then on, at rest
    /// ([ADR-0054](../../../docs/adr/0054-motion-sampled-at-presentation-drawn-apart-from-told.md)).
    fn tell_motion_ended(&mut self, output: OutputId, at: Duration) {
        let Some(index) = self.output_index(output) else {
            return;
        };
        self.outputs[index].told = self.motion.told_visible(output, at);
        self.tell_windows();
        self.arm_hidden_frames();
        self.update_preferred_descriptions();
        let seat = self.outputs[index].seat;
        if self.pointer_output(seat) == Some(output) {
            self.refresh_pointer_focus(seat);
        }
    }

    /// Tells each window its size and states, and moves each between shown and hidden, as each
    /// output's `told` says: a window told it is visible there enters it and is told its place's
    /// size and states; any other is hidden: told `suspended`, it leaves its output and its
    /// content updates are discarded.
    fn tell_windows(&mut self) {
        // Each window's states, read in one walk of the layout: asking the layout window by
        // window costs a search of each one's workspace, the square of a busy workspace's windows.
        let states: HashMap<WindowId, LayoutStates> = self
            .layout
            .window_states()
            .into_iter()
            .map(|(window, info)| {
                let states = LayoutStates {
                    fullscreen: info.fullscreen || info.fake_fullscreen,
                    full_width: info.full_width,
                    minimised: info.minimised,
                };
                (window, states)
            })
            .collect();
        let mut told: HashMap<WindowId, (OutputId, Option<Placed>)> = HashMap::new();
        let mut placed_anywhere: HashMap<WindowId, Placed> = HashMap::new();
        for output in &self.outputs {
            let places: HashMap<WindowId, Placed> = output
                .placed
                .iter()
                .map(|placed| (placed.window, *placed))
                .collect();
            for &window in &output.told {
                told.insert(window, (output.id, places.get(&window).copied()));
            }
            placed_anywhere.extend(places);
        }
        let mut windows: Vec<(WindowId, WlSurface)> = self
            .windows
            .keys()
            .filter_map(|&window| self.root_of(window).map(|root| (window, root)))
            .collect();
        // In the order they opened, so that a test reads configures in a stable order.
        windows.sort_by_key(|(window, _)| *window);
        self.counters.windows_looked_at_for_hidden_frames += windows.len() as u64;
        for (window, root) in windows {
            let opening = self
                .toplevels
                .get_mut(&root.id())
                .and_then(|toplevel| toplevel.opening.take());
            let layout_states = states.get(&window).copied().unwrap_or_default();
            match told.get(&window) {
                Some(&(output, placed)) => {
                    // Its first buffer is a cause of this output's frame alone, not of every
                    // output's, as the change of the layout would be.
                    if let Some(opening) = opening {
                        self.note_draw_cause(output, opening);
                    }
                    // The output calls it back from now on.
                    self.hidden_window_stops_waiting(&root);
                    // The output, and with it its scale, before the configure: the client then
                    // draws the buffer that acknowledges it at the right scale.
                    self.move_to_output(&root, Some(output));
                    let told = match placed {
                        Some(placed) => Told {
                            size: Some(placed.configure),
                            corner: Some((placed.rect.x, placed.rect.y)),
                            fullscreen: placed.fullscreen,
                            full_width: layout_states.full_width,
                            activated: placed.activated,
                            hidden: false,
                            minimised: false,
                        },
                        // Still drawn while it slides out of view, no longer arranged: visible
                        // until the motion ends, at the size and place it has.
                        None => Told {
                            size: None,
                            corner: None,
                            fullscreen: layout_states.fullscreen,
                            full_width: layout_states.full_width,
                            activated: false,
                            hidden: false,
                            minimised: false,
                        },
                    };
                    self.tell(&root, told);
                }
                None => {
                    // Hidden where it is: an X11 window keeps its place in X11, and a hidden
                    // fullscreen game its emulated mode's (ADR-0069). A window placed somewhere,
                    // scrolled out of view, has its state in its place.
                    let placed = placed_anywhere.get(&window);
                    let told = Told {
                        size: placed.map(|placed| placed.configure),
                        corner: None,
                        fullscreen: placed
                            .map_or(layout_states.fullscreen, |placed| placed.fullscreen),
                        full_width: layout_states.full_width,
                        activated: false,
                        hidden: true,
                        minimised: layout_states.minimised,
                    };
                    self.tell(&root, told);
                    self.move_to_output(&root, None);
                    discard_presentation_feedback(&self.window_trees(&root));
                    self.hidden_window_may_wait(&root);
                }
            }
        }
        // Xwayland finds the window under the pointer through X11's stacking.
        self.restack_x11_windows();
    }

    /// Records the output a toplevel is shown on, and sends its surfaces `wl_surface.enter` and
    /// `leave` when it changes, and the new output's scale (`scale.rs`).
    fn move_to_output(&mut self, root: &WlSurface, output: Option<OutputId>) {
        let Some(toplevel) = self.toplevels.get_mut(&root.id()) else {
            return;
        };
        let before = std::mem::replace(&mut toplevel.shown_on, output);
        if before == output {
            return;
        }
        // At an arrangement, or where a motion ends.
        if let Some(window) = toplevel.window {
            self.events.window_moved(window);
        }
        if let Some(before) = before {
            self.leave_output(root, before);
        }
        if let Some(output) = output
            && let Some(index) = self.output_index(output)
        {
            let smithay_output = &self.outputs[index].output;
            for tree in self.window_trees(root) {
                with_surfaces_surface_tree(&tree, |surface, _| smithay_output.enter(surface));
                self.tell_preferred_scale(&tree, output);
            }
        }
    }

    /// Sends `wl_surface.leave` for `output` to every surface of the toplevel of `root` and of
    /// its popups.
    pub(crate) fn leave_output(&mut self, root: &WlSurface, output: OutputId) {
        if let Some(index) = self.output_index(output) {
            let smithay_output = &self.outputs[index].output;
            for tree in self.window_trees(root) {
                with_surfaces_surface_tree(&tree, |surface, _| smithay_output.leave(surface));
            }
        }
    }

    /// At a refresh boundary, gives each seat's keyboard to the window the seat focuses, or to
    /// the topmost popup of a grab on it; and puts each seat's pointer on what is under it now
    /// that windows moved, unless they move on its output: then its focus waits for the next
    /// pointer event or the motion's end (ADR-0054). Only here does a keyboard change window:
    /// between boundaries, `popups.rs` moves it within the window it is on, and a click moves the
    /// seat's focus.
    fn focus_keyboard(&mut self) {
        for seat in self.seat_ids() {
            let window = self
                .layout
                .focused(seat)
                .and_then(|window| self.root_of(window));
            self.give_keyboard_to(seat, window);
            if !self.pointer_in_motion(seat) {
                self.refresh_pointer_focus(seat);
            }
        }
    }

    /// Gives `seat`'s keyboard to the toplevel surface `window`, or to the topmost popup of a
    /// grab on it, and the seat's selections with it: the selections first, for
    /// `wl_data_device` asks that a client be told the selection just before its keyboard
    /// `enter`. A window of another seat's client is never given it. Every change of a keyboard
    /// focus goes through here.
    pub(crate) fn give_keyboard_to(&mut self, seat: SeatId, window: Option<WlSurface>) {
        let window = window.filter(|window| seat_of_surface(window) == seat);
        let focus = self.keyboard_focus(seat, window);
        let Some(keyboard) = self.seat(seat).map(|data| data.keyboard.clone()) else {
            return;
        };
        if keyboard.current_focus() != focus {
            self.give_selections_to(seat, focus.as_ref());
            keyboard.set_focus(self, focus.clone(), SERIAL_COUNTER.next_serial());
            // X11 has its own input focus, which its manager sets.
            self.focus_x11(seat, focus.as_ref());
        }
    }

    /// Arms the hidden windows' deadline at the earliest time a hidden window waiting
    /// ([`HiddenFrames`]), or an X11 menu no output shows, may next get its frame callbacks;
    /// disarms it when none waits. A window the layout refused counts as hidden, so that its
    /// client does not wait for ever. No window is looked at: an arrangement counts the windows it
    /// hides that wait as it tells them (`tell_windows`), so that thousands of refused windows
    /// cost it nothing.
    pub(crate) fn arm_hidden_frames(&mut self) {
        let now = self.clock.now();
        let menus = self
            .x11_unseen_menus()
            .into_iter()
            .filter(|(surface, _)| waits_for_frame(std::slice::from_ref(surface)))
            .map(|(_, last)| hidden_frame_due(last, now));
        let due = menus.chain(self.hidden_frames.earliest()).min();
        self.clock.disarm(Deadline::HiddenFrames);
        if let Some(at) = due {
            self.clock.arm(Deadline::HiddenFrames, at);
        }
    }

    /// The hidden windows' deadline: each hidden window waiting whose last callbacks are a second
    /// old gets the frame callbacks it waits for, taken from [`HiddenFrames`] alone, never by a
    /// walk of every window. Its second starts again even if it had none to get, so that this
    /// deadline is never armed twice at one time.
    fn send_hidden_frames(&mut self) {
        let now = self.clock.now();
        for root in self.hidden_frames.take_due(now) {
            if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                toplevel.hidden_wait = None;
            }
            self.send_frames(&root, now);
            if let Some(toplevel) = self.toplevels.get_mut(&root.id()) {
                toplevel.last_frame_sent = Some(now);
            }
        }
        let menus: Vec<WlSurface> = self
            .x11_unseen_menus()
            .into_iter()
            .filter(|(_, last)| hidden_frame_due(*last, now) <= now)
            .map(|(surface, _)| surface)
            .collect();
        for menu in menus {
            let sent = send_frame_callbacks(std::slice::from_ref(&menu), now);
            self.counters.frame_callbacks += sent;
            self.x11_menu_called_back(&menu, now);
        }
        self.arm_hidden_frames();
    }
}

/// The hidden windows waiting for frame callbacks, ordered by when their callbacks are due: a
/// window no output shows, hidden by an arrangement or refused, counts here from the commit that
/// asks one, or the arrangement that hides it waiting, until its callbacks are sent, an output
/// shows it, it is minimised, it is neither mapped nor refused any more, or it goes
/// ([`Toplevel::hidden_wait`](crate::shell::Toplevel)). The hidden windows' deadline takes the
/// windows due from here rather than walking every window: the caps on windows bound those in the
/// layout, not those refused, which are as many as their clients make. A window is its toplevel's
/// surface; the unit tests give a number.
#[derive(Debug)]
pub(crate) struct HiddenFrames<Window = WlSurface> {
    /// Each window waiting, by where it waits.
    waiting: BTreeMap<HiddenWait, Window>,
    /// The order the next window to wait takes.
    next_order: u64,
}

/// Where a window waits among [`HiddenFrames`]: when its callbacks are due, then the order it
/// came in, which tells apart windows due at the same time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HiddenWait {
    due: Duration,
    order: u64,
}

impl<Window> Default for HiddenFrames<Window> {
    fn default() -> Self {
        HiddenFrames {
            waiting: BTreeMap::new(),
            next_order: 0,
        }
    }
}

impl<Window> HiddenFrames<Window> {
    /// `window` waits for callbacks due at `due`: where it waits.
    fn add(&mut self, due: Duration, window: Window) -> HiddenWait {
        let wait = HiddenWait {
            due,
            order: self.next_order,
        };
        self.next_order += 1;
        self.waiting.insert(wait, window);
        wait
    }

    /// The window that waits at `wait` waits no longer.
    fn remove(&mut self, wait: HiddenWait) {
        self.waiting.remove(&wait);
    }

    /// When the first window's callbacks are due; none when none waits.
    fn earliest(&self) -> Option<Duration> {
        self.waiting.keys().next().map(|wait| wait.due)
    }

    /// Takes the windows whose callbacks are due at `now`, the earliest first.
    fn take_due(&mut self, now: Duration) -> Vec<Window> {
        let after_now = HiddenWait {
            due: now.saturating_add(Duration::from_nanos(1)),
            order: 0,
        };
        let later = self.waiting.split_off(&after_now);
        std::mem::replace(&mut self.waiting, later)
            .into_values()
            .collect()
    }

    /// Whether it holds exactly the windows that wait at `waits`, for tests
    /// (`State::check_windows`).
    pub(crate) fn holds(&self, waits: impl Iterator<Item = HiddenWait>) -> bool {
        let mut held: Vec<HiddenWait> = waits.collect();
        held.sort_unstable();
        held.iter().eq(self.waiting.keys())
    }
}

/// What a refresh that runs was armed with, taken from its output when its deadline fires.
#[derive(Debug, Clone, Copy)]
struct Running {
    frame: FrameId,
    /// When it was first armed.
    armed: Duration,
    /// Its deadline, as last aimed.
    ran: Duration,
    aimed: RefreshAt,
    /// The time its frame samples the output's motion at.
    sample_at: Duration,
    /// Whether it was armed at once, the output being idle.
    at_once: bool,
    /// Whether it was armed for something new, unpaced.
    for_content: bool,
}

impl Running {
    /// What `output`'s refresh was armed with, which no longer waits for something new.
    fn take(output: &mut VirtualOutput) -> Running {
        Running {
            frame: output.frame,
            armed: output.frame_armed_at,
            ran: output.armed_at,
            aimed: output.armed_refresh,
            sample_at: output.armed_sample_at,
            at_once: output.armed_at_once,
            for_content: std::mem::take(&mut output.armed_for_content),
        }
    }
}

/// What a refresh's drawing did.
enum Drawing {
    /// Drawn, from `started`, when its elements began to be built, which imports its clients'
    /// new buffers; `damaged` rectangles.
    Drawn { started: Instant, damaged: usize },
    /// Nothing was damaged.
    Unchanged,
    /// The renderer failed: logged, at most a line a [`FAILED_DRAWINGS_LOG_PERIOD`], and the
    /// content updates are not shown.
    Failed,
}

/// How often an output whose frames keep failing to draw logs it again, on Yuna's clock.
pub const FAILED_DRAWINGS_LOG_PERIOD: Duration = Duration::from_secs(10);

/// What is logged of an output's frames that fail to draw: the first failure of a run, then at
/// most one line a [`FAILED_DRAWINGS_LOG_PERIOD`], which counts the failures not logged since,
/// and the run's end. A renderer that keeps failing so writes a line every 10 s, not one a frame.
#[derive(Debug, Default)]
pub(crate) struct FailedDrawings {
    /// When the run's last line was logged; `None` outside a run.
    logged_at: Option<Duration>,
    /// The failures since that line.
    not_logged: u64,
    /// The run's failures.
    run: u64,
}

impl FailedDrawings {
    /// A frame failed to draw at `now`: `Some` with the failures not logged since the last line
    /// if this one is logged, `None` if it is only counted.
    pub(crate) fn failed(&mut self, now: Duration) -> Option<u64> {
        self.run = self.run.saturating_add(1);
        let due = self
            .logged_at
            .is_none_or(|logged_at| now.saturating_sub(logged_at) >= FAILED_DRAWINGS_LOG_PERIOD);
        if !due {
            self.not_logged = self.not_logged.saturating_add(1);
            return None;
        }
        self.logged_at = Some(now);
        Some(std::mem::take(&mut self.not_logged))
    }

    /// A frame was drawn, or found unchanged: `Some` with the run's failures if a run of them
    /// ends.
    pub(crate) fn drew(&mut self) -> Option<u64> {
        self.logged_at?;
        let run = self.run;
        *self = FailedDrawings::default();
        Some(run)
    }
}

/// An output's recent drawings, from which its lead is predicted.
#[derive(Debug, Default)]
pub(crate) struct Drawings {
    /// When each drawing ended and how long it took from its deadline, oldest first, none
    /// ended [`DRAWING_WINDOW`] or longer ago: at most one a boundary, so a scan stays short.
    recent: VecDeque<(Duration, Duration)>,
    /// How long the last drawing took, however long ago it ended.
    last: Option<Duration>,
}

impl Drawings {
    /// Records a drawing that ended at `ended` and took `took` from its deadline.
    pub(crate) fn record(&mut self, ended: Duration, took: Duration) {
        self.forget_old(ended);
        self.recent.push_back((ended, took));
        self.last = Some(took);
    }

    /// The lead at `now` of an output of refresh period `period`: the longest drawing of the
    /// last [`DRAWING_WINDOW`], at least [`DRAWING_FLOOR`], plus [`LEAD_MARGIN`], at most
    /// `period`.
    pub(crate) fn lead(&mut self, now: Duration, period: Duration) -> Duration {
        self.longest(now)
            .max(DRAWING_FLOOR)
            .saturating_add(LEAD_MARGIN)
            .min(period)
    }

    /// The longest drawing of the last [`DRAWING_WINDOW`] at `now`, as it took; zero when there
    /// was none.
    pub(crate) fn longest(&mut self, now: Duration) -> Duration {
        self.forget_old(now);
        self.recent
            .iter()
            .map(|&(_, took)| took)
            .max()
            .unwrap_or(Duration::ZERO)
    }

    /// How long a drawing starting at `now` is expected to take, on an output of refresh period
    /// `period`: the longest of the last [`DRAWING_WINDOW`], or after rest the last one, however
    /// old; zero before any drawing; at most `period`, as the lead is, so that one slow drawing
    /// never has a frame drawn at once sample several refreshes ahead.
    pub(crate) fn expected(&mut self, now: Duration, period: Duration) -> Duration {
        let longest = self.longest(now);
        let expected = if self.recent.is_empty() {
            self.last.unwrap_or(Duration::ZERO)
        } else {
            longest
        };
        expected.min(period)
    }

    fn forget_old(&mut self, now: Duration) {
        while self
            .recent
            .front()
            .is_some_and(|&(ended, _)| ended.saturating_add(DRAWING_WINDOW) <= now)
        {
            self.recent.pop_front();
        }
    }
}

/// When a hidden window whose last frame callbacks went out at `last` may get its next ones.
fn hidden_frame_due(last: Option<Duration>, now: Duration) -> Duration {
    last.map_or(now, |last| {
        last.saturating_add(HIDDEN_FRAME_INTERVAL).max(now)
    })
}

impl State {
    /// The surfaces whose trees make the window whose toplevel surface is `root`: its own, its
    /// popups', and, for an X11 window, its menus' (`xwayland/menus.rs`). They are drawn, called
    /// back, told presented and enter outputs together.
    pub(crate) fn window_trees(&self, root: &WlSurface) -> Vec<WlSurface> {
        let mut trees = window_surface_trees(root);
        trees.extend(self.x11_menus_with(root));
        trees
    }
}

/// Whether any drawn surface of `trees`, a window's surface trees, waits for a frame callback.
pub(crate) fn waits_for_frame(trees: &[WlSurface]) -> bool {
    let mut waits = false;
    for_each_drawn_surface(trees, |attributes| {
        waits |= !attributes.frame_callbacks.is_empty()
    });
    waits
}

/// Sends every frame callback the drawn surfaces of `trees` wait for, with `time` in milliseconds
/// as `wl_callback.done` carries it, and returns how many were sent.
fn send_frame_callbacks(trees: &[WlSurface], time: Duration) -> u64 {
    // wl_callback's time is milliseconds in 32 bits, which wrap, as Wayland intends.
    let millis = time.as_millis() as u32;
    let mut sent = 0;
    for_each_drawn_surface(trees, |attributes| {
        for callback in attributes.frame_callbacks.drain(..) {
            callback.done(millis);
            sent += 1;
        }
    });
    sent
}

/// Runs `f` on the current state of each surface that has a buffer, in the surface trees
/// `trees`. A surface without one is not drawn, nor are the surfaces under it: their frame
/// callbacks wait, as Smithay's own helpers have them wait.
fn for_each_drawn_surface(trees: &[WlSurface], mut f: impl FnMut(&mut SurfaceAttributes)) {
    for tree in trees {
        // The walk holds each surface's state while it visits it: the callbacks read the state
        // they are given, never through `with_states` again, which would wait for itself.
        with_surface_tree_downward(
            tree,
            (),
            |_, states, ()| {
                if is_drawn(states) {
                    TraversalAction::DoChildren(())
                } else {
                    TraversalAction::SkipChildren
                }
            },
            |_, states, ()| {
                if is_drawn(states) {
                    f(states.cached_state.get::<SurfaceAttributes>().current());
                }
            },
            |_, _, ()| true,
        );
    }
}

/// Whether a surface has something to draw: a buffer, its size known.
fn is_drawn(states: &SurfaceData) -> bool {
    states
        .data_map
        .get::<RendererSurfaceStateUserData>()
        .and_then(|state| state.lock().ok().map(|state| state.view().is_some()))
        .unwrap_or(false)
}

/// Whether a surface waits for presentation feedback.
fn has_presentation_feedback(states: &SurfaceData) -> bool {
    !states
        .cached_state
        .get::<PresentationFeedbackCachedState>()
        .current()
        .callbacks
        .is_empty()
}

/// Tells the clients of the surfaces of `trees` that their content updates were not shown.
pub(crate) fn discard_presentation_feedback(trees: &[WlSurface]) {
    for tree in trees {
        with_surfaces_surface_tree(tree, |_, states| {
            if let Some(mut feedback) =
                SurfacePresentationFeedback::from_states(states, Kind::empty())
            {
                feedback.discarded();
            }
        });
    }
}

/// What the arrangement tells a window of the layout's states, read once for all windows.
#[derive(Debug, Default, Clone, Copy)]
struct LayoutStates {
    /// It is fullscreen, or fake fullscreen.
    fullscreen: bool,
    /// Its column is full width, or it is maximised.
    full_width: bool,
    /// It is minimised (ADR-0168).
    minimised: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);
    const PERIOD_240_HZ: Duration = Duration::from_nanos(4_166_666);

    /// A renderer that fails at each of 4,803 refreshes of 240 Hz, just over 20 s, logs three
    /// lines, the first failure and one each 10 s, then one when it draws again; the next
    /// failure begins a new run, logged at once.
    #[test]
    fn a_run_of_failed_drawings_logs_a_line_a_period_and_its_end() {
        let mut failures = FailedDrawings::default();
        let mut logged = Vec::new();
        for refresh in 0..4803 {
            let now = PERIOD_240_HZ * refresh;
            if let Some(not_logged) = failures.failed(now) {
                logged.push((refresh, not_logged));
            }
        }
        assert_eq!(logged, vec![(0, 0), (2401, 2400), (4802, 2400)]);
        assert_eq!(failures.drew(), Some(4803));
        assert_eq!(failures.drew(), None);
        assert_eq!(failures.failed(30 * 1000 * MS), Some(0));
    }

    #[test]
    fn with_no_drawing_the_lead_is_the_floor_and_the_margin() {
        let mut drawings = Drawings::default();
        assert_eq!(drawings.lead(Duration::ZERO, PERIOD_240_HZ), 3 * MS);
        assert_eq!(drawings.longest(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn the_longest_recent_drawing_has_neither_floor_nor_margin() {
        let mut drawings = Drawings::default();
        let t = Duration::from_secs(100);
        drawings.record(t, MS / 2);
        drawings.record(t + 4 * MS, MS / 4);
        assert_eq!(drawings.longest(t + 5 * MS), MS / 2);
        assert_eq!(drawings.longest(t + DRAWING_WINDOW), MS / 4);
        assert_eq!(
            drawings.longest(t + 4 * MS + DRAWING_WINDOW),
            Duration::ZERO
        );
    }

    #[test]
    fn after_rest_a_drawing_is_expected_to_take_as_long_as_the_last() {
        let mut drawings = Drawings::default();
        assert_eq!(
            drawings.expected(Duration::ZERO, PERIOD_240_HZ),
            Duration::ZERO
        );
        let t = Duration::from_secs(100);
        drawings.record(t, 3 * MS);
        drawings.record(t + 4 * MS, MS);
        assert_eq!(drawings.expected(t + 5 * MS, PERIOD_240_HZ), 3 * MS);
        assert_eq!(
            drawings.expected(t + 60 * DRAWING_WINDOW, PERIOD_240_HZ),
            MS
        );
    }

    #[test]
    fn a_drawing_is_expected_to_take_at_most_one_period() {
        let mut drawings = Drawings::default();
        let t = Duration::from_secs(100);
        drawings.record(t, 20 * MS);
        assert_eq!(drawings.expected(t + MS, PERIOD_240_HZ), PERIOD_240_HZ);
        assert_eq!(
            drawings.expected(t + 60 * DRAWING_WINDOW, PERIOD_240_HZ),
            PERIOD_240_HZ
        );
    }

    #[test]
    fn the_lead_is_the_longest_recent_drawing_and_the_margin() {
        let mut drawings = Drawings::default();
        let t = Duration::from_secs(100);
        drawings.record(t, 2_500 * Duration::from_micros(1));
        drawings.record(t + 4 * MS, MS);
        assert_eq!(
            drawings.lead(t + 5 * MS, PERIOD_240_HZ),
            3_500 * Duration::from_micros(1)
        );
    }

    #[test]
    fn the_lead_is_at_most_one_period() {
        let mut drawings = Drawings::default();
        let t = Duration::from_secs(100);
        drawings.record(t, 50 * MS);
        assert_eq!(drawings.lead(t, PERIOD_240_HZ), PERIOD_240_HZ);
    }

    #[test]
    fn a_drawing_stops_counting_half_a_second_after_it_ended() {
        let mut drawings = Drawings::default();
        let t = Duration::from_secs(100);
        drawings.record(t, 3 * MS);
        let just_before = t + DRAWING_WINDOW - Duration::from_nanos(1);
        assert_eq!(drawings.lead(just_before, PERIOD_240_HZ), 4 * MS);
        assert_eq!(drawings.lead(t + DRAWING_WINDOW, PERIOD_240_HZ), 3 * MS);
        assert!(drawings.recent.is_empty());
    }

    #[test]
    fn hidden_windows_are_taken_once_due_the_earliest_first() {
        let mut hidden = HiddenFrames::default();
        let t = Duration::from_secs(100);
        let late = hidden.add(t + 2 * MS, "late");
        hidden.add(t, "first");
        hidden.add(t, "second, due at the same time");
        hidden.add(t + MS, "next");
        assert_eq!(hidden.earliest(), Some(t));
        assert_eq!(hidden.take_due(t - MS), Vec::<&str>::new());
        assert_eq!(
            hidden.take_due(t + MS),
            vec!["first", "second, due at the same time", "next"]
        );
        assert_eq!(hidden.earliest(), Some(t + 2 * MS));
        hidden.remove(late);
        assert_eq!(hidden.earliest(), None);
        assert_eq!(
            hidden.take_due(t + Duration::from_secs(10)),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn the_hidden_windows_held_are_those_that_hold_a_wait() {
        let mut hidden = HiddenFrames::default();
        let t = Duration::from_secs(100);
        let a = hidden.add(t, 1);
        let b = hidden.add(t, 2);
        assert!(hidden.holds([b, a].into_iter()));
        assert!(!hidden.holds([a].into_iter()));
        hidden.remove(a);
        assert!(hidden.holds([b].into_iter()));
    }
}
