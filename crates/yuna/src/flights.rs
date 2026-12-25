//! From a frame's drawing to its end: what a refresh keeps until the GPU is done with its frame,
//! and what Yuna does then
//! ([ADR-0226](../../../docs/adr/0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)).
//!
//! With GLES, a drawing is over when it returns, and its refresh ends in the same call
//! ([`State::end_refresh`]). With Vulkan, `frames.rs` gives the frame to the GPU and the loop goes
//! on; the frame is then *in flight*, held by its output ([`Flight`]):
//!
//! - its list, so that no buffer it names is forgotten, and the dmabufs it shows, so that none goes
//!   back to its client, which would draw in it;
//! - what its refresh was armed with and found, for the record, the log and the captures;
//! - the presentation feedback taken for it.
//!
//! A task waits for the GPU ([`FrameWatch`]) and wakes the loop, which ends the frame
//! ([`State::end_frames_done`]): when it was drawn, by the GPU's own clock, says the refresh it is
//! presented at and how early the output's next deadline is.
//!
//! An output has one frame in flight at most. What asks for a refresh meanwhile is noted
//! ([`VirtualOutput::refresh_wanted`](crate::output::VirtualOutput)), and that refresh is armed when
//! the frame ends, as if the loop had learned it at once: a loop told late loses no refresh by it.
//!
//! On the manual clock, a frame is waited for in the call that drew it, so that a test and an agent
//! see each frame end at the time it was drawn.
//!
//! A frame still not done after [`FRAME_BOUND`] is *overdue*: its refresh has failed, and the ones that
//! follow arrange the windows, call their clients back and fail to draw, so that a GPU that hangs
//! holds the picture alone. The GPU keeps what it may still use; once it is done, the output is
//! drawn again.
//!
//! What changes under a frame in flight:
//!
//! - **its output's size or scale**: the frame ends, is recorded and presented, but its pixels are
//!   nobody's ([`Flight::superseded`]);
//! - **its output's rate**: it is presented at the refresh it aimed at if it is done by then, as it
//!   was promised, else at one of the new rate's;
//! - **its output removed**: its feedback is discarded, and what the GPU may still use is kept aside
//!   ([`FramesOut`]) until it is done.

use std::ops::Range;
use std::time::Duration;

use calloop::ping::Ping;
use yuna_render::RenderError;
use yuna_types::{FrameId, OutputId};

use crate::Error;
use crate::capture::Failure;
use crate::clock::{ClockMode, Deadline};
use crate::frame_record::{FrameOutcome, FrameRecord};
use crate::frames::{Running, TakenFeedback, later};
use crate::output::{MAX_OUTPUTS, RefreshAt};
use crate::render::vulkan::FRAME_BOUND;
use crate::render::watch::FrameWatch;
use crate::render::{SessionRenderer, Target};
use crate::rest::PendingCauses;
use crate::scene::GivenFrame;
use crate::state::State;

/// The most frames the GPU is given and not done with: one an output, and as many of outputs that
/// went. With as many, refreshes arrange the windows, call their clients back and draw nothing, until
/// one is done: a GPU that hangs while outputs come and go holds no more images.
pub(crate) const MOST_FRAMES_OUT: usize = 2 * MAX_OUTPUTS;

/// What a refresh found, kept until it ends.
#[derive(Debug)]
pub(crate) struct Refreshed {
    pub running: Running,
    /// Why its frame is drawn, and whose commits it shows.
    pub causes: PendingCauses,
    /// The inputs and the commits its seat recorded since the output's frame before.
    pub inputs: Range<u64>,
    pub commits: Range<u64>,
    /// How many windows it shows.
    pub elements: usize,
    /// When its drawing began, on real time.
    pub began: Duration,
    /// How long it held the loop.
    pub on_the_loop: Duration,
    /// The presentation feedback of what it shows; none when nobody asked any.
    pub feedback: Option<TakenFeedback>,
}

/// What a test has become of the frames given to the GPU, in place of their own end
/// ([`Compositor::hold_frames`](crate::Compositor::hold_frames)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldFrames {
    /// Each ends when the GPU is done with it.
    Free,
    /// Each stays in flight.
    InFlight,
    /// Each is overdue at once, and stays so.
    Overdue,
}

/// A frame the GPU draws, of an output that has none other.
#[derive(Debug)]
pub(crate) struct Flight {
    /// What its refresh found; none once it is overdue, its refresh having failed.
    refreshed: Option<Refreshed>,
    given: GivenFrame,
    damaged: usize,
    /// Whether its output was given another size or scale since: what it holds is no longer what
    /// its output shows.
    superseded: bool,
    /// The image it is drawn into, once its output has another.
    target: Option<Target>,
    /// Whether its output was given another rate since.
    retimed: bool,
}

impl Flight {
    /// The frame's id, if its output will show it: it is neither overdue, nor of another size or scale
    /// than its output's now.
    pub(crate) fn frame_to_show(&self) -> Option<FrameId> {
        let refreshed = self.refreshed.as_ref().filter(|_| !self.superseded)?;
        Some(refreshed.running.frame)
    }

    /// Whether it is overdue, its refresh having failed.
    pub(crate) fn is_overdue(&self) -> bool {
        self.refreshed.is_none()
    }
}

/// Why output `id` has no new frame: its last one is overdue.
pub(crate) fn overdue_frame(id: OutputId) -> Error {
    crate::scene::not_drawn(id, RenderError::TimedOut)
}

/// Why output `id` has no new frame: the GPU has [`MOST_FRAMES_OUT`] already.
pub(crate) fn no_room_for_a_frame(id: OutputId) -> Error {
    Error::Renderer(format!(
        "output {} is not drawn: the GPU is not done with {MOST_FRAMES_OUT} frames before it",
        id.0
    ))
}

/// When a drawing ended.
struct Ended {
    /// On Yuna's clock.
    at: Duration,
    /// On real time.
    real: Duration,
    /// When the GPU began and ended it, on real time, where it tells.
    gpu: Option<Range<Duration>>,
}

/// The frames given to the GPU, beside those their outputs hold.
#[derive(Debug)]
pub(crate) struct FramesOut {
    /// What waits for them; none with GLES.
    watch: Option<FrameWatch>,
    held: HeldFrames,
    /// Those of outputs that went, each with the image it is drawn into.
    aside: Vec<(GivenFrame, Target)>,
}

impl FramesOut {
    pub(crate) fn new() -> FramesOut {
        FramesOut {
            watch: None,
            held: HeldFrames::Free,
            aside: Vec::new(),
        }
    }
}

impl State {
    /// Has frames waited for off the loop, which `done` wakes, if the renderer gives any.
    pub(crate) fn watch_frames(&mut self, done: Ping) -> Result<(), Error> {
        if let SessionRenderer::Vulkan(renderer) = &self.renderer {
            self.frames_out.watch = Some(FrameWatch::start(renderer.waiter(), done)?);
        }
        Ok(())
    }

    /// Whether output `index` is to refresh only once its last frame has ended: the GPU draws it,
    /// and it is not overdue.
    pub(crate) fn must_wait_to_draw(&self, index: usize) -> bool {
        let flight = self.outputs[index].flight.as_ref();
        flight.is_some_and(|flight| !flight.is_overdue())
    }

    /// Whether the GPU has as many frames as it may be given: see [`MOST_FRAMES_OUT`].
    pub(crate) fn too_many_frames_out(&self) -> bool {
        self.frames_out() >= MOST_FRAMES_OUT
    }

    /// How many frames given to the GPU have not ended.
    pub(crate) fn frames_out(&self) -> usize {
        let flights = self.outputs.iter().filter(|o| o.flight.is_some()).count();
        flights + self.frames_out.aside.len()
    }

    /// Whether a task waits for the frames given to the GPU: none does with GLES, nor once it ended.
    fn frames_are_watched(&self) -> bool {
        let watch = self.frames_out.watch.as_ref();
        watch.is_some_and(FrameWatch::runs)
    }

    /// Ends the frames the GPU is done with when no task says so.
    pub(crate) fn look_at_unwatched_frames(&mut self) {
        // Asked at each refresh armed: with GLES, there is no task and nothing to look at.
        if self.frames_out.watch.is_some() && self.has_frames_out() && !self.frames_are_watched() {
            self.end_frames_done();
        }
    }

    /// Output `index`'s frame, `given`, is the GPU's: it ends when the GPU is done.
    pub(crate) fn frame_given(
        &mut self,
        index: usize,
        refreshed: Refreshed,
        damaged: usize,
        given: GivenFrame,
    ) {
        let frame = given.frame;
        self.outputs[index].flight = Some(Box::new(Flight {
            refreshed: Some(refreshed),
            given,
            damaged,
            superseded: false,
            target: None,
            retimed: false,
        }));
        match self.frames_out.held {
            HeldFrames::Free => {}
            HeldFrames::InFlight => return,
            HeldFrames::Overdue => return self.flight_overdue(index),
        }
        let watched = self.frames_out.watch.as_ref().filter(|watch| watch.runs());
        if (watched.is_none() || self.clock.mode() == ClockMode::Manual)
            && let SessionRenderer::Vulkan(renderer) = &self.renderer
        {
            // Whether it was done in time is asked below, a wait that failed being no answer.
            let _ = renderer.wait(&frame, FRAME_BOUND);
            if renderer.is_done(&frame) != Ok(false) {
                self.end_flight(index);
                return;
            }
            if let Some(watch) = watched {
                watch.add(frame);
            }
            self.flight_overdue(index);
        } else if let Some(watch) = watched {
            watch.add(frame);
        }
    }

    /// Has the frames given to the GPU from now on held as `held` says, and ends those no longer
    /// held, waiting for the GPU: a test's.
    pub(crate) fn hold_frames(&mut self, held: HeldFrames) {
        self.frames_out.held = held;
        if held == HeldFrames::Free {
            if let SessionRenderer::Vulkan(renderer) = &self.renderer {
                let flights = self
                    .outputs
                    .iter()
                    .filter_map(|output| output.flight.as_ref());
                let given = flights.map(|flight| &flight.given);
                let aside = self.frames_out.aside.iter().map(|(given, _)| given);
                for given in given.chain(aside) {
                    // One that fails is ended below as the renderer says.
                    let _ = renderer.wait(&given.frame, FRAME_BOUND);
                }
            }
            self.end_frames_done();
        }
    }

    /// Whether a frame given to the GPU has not ended.
    pub(crate) fn has_frames_out(&self) -> bool {
        self.frames_out() > 0
    }

    /// Ends every frame the GPU is done with, arms the refreshes that waited for it, and finds the
    /// frames that are overdue.
    pub(crate) fn end_frames_done(&mut self) {
        if self.frames_out.held != HeldFrames::Free || !self.has_frames_out() {
            return;
        }
        let watched = self.frames_are_watched();
        let SessionRenderer::Vulkan(renderer) = &self.renderer else {
            return;
        };
        if !watched {
            // The task ended with frames in flight, which nothing will tell done.
            let flights = self.outputs.iter().filter_map(|o| o.flight.as_ref());
            for flight in flights.filter(|flight| !flight.is_overdue()) {
                let _ = renderer.wait(&flight.given.frame, FRAME_BOUND);
            }
        }
        // A device lost is done too: it draws nothing more.
        let is_done = |given: &GivenFrame| renderer.is_done(&given.frame) != Ok(false);
        let aside = std::mem::take(&mut self.frames_out.aside);
        let (done, still): (Vec<_>, Vec<_>) =
            aside.into_iter().partition(|(given, _)| is_done(given));
        let ended: Vec<OutputId> = self
            .outputs
            .iter()
            .filter(|output| {
                let flight = output.flight.as_ref();
                flight.is_some_and(|flight| is_done(&flight.given))
            })
            .map(|output| output.id)
            .collect();
        self.frames_out.aside = still;
        let room = !done.is_empty() || !ended.is_empty();
        for (given, _image) in done {
            self.take_back(given);
        }
        for id in ended {
            if let Some(index) = self.output_index(id) {
                self.end_flight(index);
            }
        }
        let now = self.clock.now();
        if room {
            // Those that found the GPU with too many frames; one that waits for its own goes on.
            for index in 0..self.outputs.len() {
                if !self.must_wait_to_draw(index) {
                    self.arm_refresh_if_wanted(self.outputs[index].id, now);
                }
            }
        }
        let real = self.clock.real_now();
        for index in 0..self.outputs.len() {
            let flight = self.outputs[index].flight.as_ref();
            if flight
                .and_then(|flight| flight.refreshed.as_ref())
                .is_some_and(|refreshed| real.saturating_sub(refreshed.began) >= FRAME_BOUND)
            {
                self.flight_overdue(index);
            }
        }
    }

    /// Output `index`'s frame is overdue: its refresh has failed, and its next ones wait for it no
    /// more. Its causes are the next frame's too.
    fn flight_overdue(&mut self, index: usize) {
        let output = &mut self.outputs[index];
        let id = output.id;
        let flight = output.flight.as_mut();
        let Some(refreshed) = flight.and_then(|flight| flight.refreshed.take()) else {
            return;
        };
        output.draw_causes.put_back(refreshed.causes.clone());
        self.log_failed_drawing(index, &overdue_frame(id));
        self.fail_refresh(index, refreshed);
        self.arm_refresh_if_wanted(id, self.clock.now());
    }

    /// Waits for output `index`'s frame in flight, if any, and ends it: for a caller of the
    /// library's that reads its pixels.
    pub(crate) fn wait_for_flight(&mut self, index: usize) {
        if let (SessionRenderer::Vulkan(renderer), Some(flight)) =
            (&self.renderer, &self.outputs[index].flight)
        {
            let frame = flight.given.frame;
            let _ = renderer.wait(&frame, FRAME_BOUND);
            self.end_frames_done();
        }
    }

    /// Output `index`, about to be given another size, has `old` no more, the image its frame in
    /// flight is drawn into.
    pub(crate) fn flight_resized(&mut self, index: usize, old: Target) {
        if let Some(flight) = &mut self.outputs[index].flight {
            flight.superseded = true;
            flight.target.get_or_insert(old);
        }
    }

    /// Output `index` was given another scale: its frame in flight holds the old one's.
    pub(crate) fn flight_rescaled(&mut self, index: usize) {
        if let Some(flight) = &mut self.outputs[index].flight {
            flight.superseded = true;
        }
    }

    /// Output `index` is about to be given another rate: the refresh its frame in flight aims at,
    /// which it keeps if it is done by then, is its last of the old one.
    pub(crate) fn flight_retimed(&mut self, index: usize) {
        let output = &mut self.outputs[index];
        if let Some(flight) = &mut output.flight
            && let Some(refreshed) = &flight.refreshed
        {
            flight.retimed = true;
            output.last_refresh = later(output.last_refresh, refreshed.running.aimed);
        }
    }

    /// Keeps aside what the GPU may still use of `flight`, whose output is gone, `target` with it.
    pub(crate) fn keep_flight_aside(&mut self, flight: Flight, target: Target) {
        let Flight {
            refreshed,
            given,
            target: old,
            ..
        } = flight;
        if let Some(mut feedback) = refreshed.and_then(|refreshed| refreshed.feedback) {
            feedback.discarded();
        }
        self.frames_out.aside.push((given, old.unwrap_or(target)));
    }

    /// Gives back what `given`, done, held: its list to the scene, its dmabufs to their clients.
    fn take_back(&mut self, given: GivenFrame) {
        if let Some(feed) = &mut self.scene_feed {
            feed.take_back(given);
        }
        // The buffers it alone kept named may go, and be told released.
        self.buffers_changed = true;
    }

    /// Ends output `index`'s frame in flight, which the GPU is done with, and arms the refresh that
    /// waited for it.
    fn end_flight(&mut self, index: usize) {
        let Some(flight) = self.outputs[index].flight.take() else {
            return;
        };
        let Flight {
            refreshed,
            given,
            damaged,
            superseded,
            target,
            retimed,
        } = *flight;
        let id = self.outputs[index].id;
        let frame = given.frame;
        let Some(refreshed) = refreshed else {
            // Overdue: whatever changed since, the output is drawn again, whole.
            self.take_back(given);
            self.arm_refresh(id);
            return;
        };
        let ended = self.when_ended(index, &refreshed, &frame, target.as_ref());
        self.take_back(given);
        let since = match &ended {
            Ok(ended) => ended.at,
            Err(_) => self.clock.now(),
        };
        match ended {
            Ok(ended) => {
                if !superseded && let Target::Vulkan(target) = &mut self.outputs[index].target {
                    target.holds(frame);
                }
                self.frame_drawn(index, refreshed, damaged, &ended, retimed);
            }
            Err(error) => {
                self.log_failed_drawing(index, &crate::scene::not_drawn(id, error));
                self.fail_refresh(index, refreshed);
            }
        }
        self.arm_refresh_if_wanted(id, since);
    }

    /// When `frame`, of output `index` and done, was drawn: by the GPU's clock on the real clock, so
    /// that the loop's own delays count for nothing, or now. Fails if the GPU was lost.
    fn when_ended(
        &mut self,
        index: usize,
        refreshed: &Refreshed,
        frame: &yuna_render::Frame,
        target: Option<&Target>,
    ) -> Result<Ended, RenderError> {
        let real = self.clock.real_now();
        let (SessionRenderer::Vulkan(renderer), Target::Vulkan(target)) = (
            &mut self.renderer,
            target.unwrap_or(&self.outputs[index].target),
        ) else {
            return Err(RenderError::Foreign);
        };
        renderer.is_done(frame)?;
        // A clock that cannot be read costs the frame nothing but its times.
        let times = renderer.gpu_times(&target.canvas, frame).unwrap_or(None);
        let gpu = times.and_then(|times| times.span);
        let given = refreshed.began.saturating_add(refreshed.on_the_loop);
        let real = match &gpu {
            Some(span) => span.end.clamp(given.min(real), real),
            None => real,
        };
        Ok(Ended {
            at: match self.clock.mode() {
                ClockMode::Real => real,
                ClockMode::Manual => self.clock.now(),
            },
            real,
            gpu,
        })
    }

    /// Output `index`'s frame was drawn in the call that gave it, as GLES draws, `at` on Yuna's clock.
    pub(crate) fn frame_drawn_now(
        &mut self,
        index: usize,
        refreshed: Refreshed,
        damaged: usize,
        at: Duration,
    ) {
        let ended = Ended {
            at,
            real: refreshed.began.saturating_add(refreshed.on_the_loop),
            gpu: None,
        };
        self.frame_drawn(index, refreshed, damaged, &ended, false);
    }

    /// Output `index`'s frame was drawn, `ended` saying when: it is counted, its lead learns from
    /// it, and it is presented at the refresh it reached.
    fn frame_drawn(
        &mut self,
        index: usize,
        refreshed: Refreshed,
        damaged: usize,
        ended: &Ended,
        retimed: bool,
    ) {
        self.counters.frames_drawn += 1;
        let output = &mut self.outputs[index];
        output.drawn_frames += 1;
        self.rest.frame_drawn(output.seat, &refreshed.causes);
        if let Some(failed) = output.failed_drawings.drew() {
            tracing::info!(output = output.id.0, failed, "frames are drawn again");
        }
        let running = &refreshed.running;
        let aimed = running.aimed;
        output
            .drawings
            .record(ended.at, ended.at.saturating_sub(running.ran));
        // When the drawing could first show, and never before the refresh it aimed at. That one is
        // the old rate's once the rate changed: kept if reached.
        let presented = if retimed && ended.at <= aimed.at {
            aimed
        } else {
            output.timing.present(ended.at, aimed, output.last_refresh)
        };
        let micros = |time: Duration| u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
        tracing::debug!(
            output = output.id.0,
            elements = refreshed.elements,
            damaged_rectangles = damaged,
            took_us = micros(ended.real.saturating_sub(refreshed.began)),
            on_the_loop_us = micros(refreshed.on_the_loop),
            gpu_started_at_us = ended.gpu.as_ref().map(|gpu| micros(gpu.start)),
            gpu_ended_at_us = ended.gpu.as_ref().map(|gpu| micros(gpu.end)),
            lead_us = micros(aimed.at.saturating_sub(running.ran)),
            at_once = running.at_once,
            frame = running.frame.0,
            causes = %refreshed.causes.causes(),
            boundary = aimed.seq,
            presented = presented.seq,
            presented_at_us = micros(presented.at),
            "frame drawn"
        );
        self.end_refresh(index, refreshed, Some(ended.at), presented);
    }

    /// Ends output `index`'s refresh, shown from `presented`: records it, copies the captures its
    /// frame was to serve, and holds its presentation feedback until then. `drawn` is when its
    /// frame was drawn; none when nothing had changed.
    pub(crate) fn end_refresh(
        &mut self,
        index: usize,
        mut refreshed: Refreshed,
        drawn: Option<Duration>,
        presented: RefreshAt,
    ) {
        let outcome = match drawn {
            Some(_) => FrameOutcome::Drawn,
            None => FrameOutcome::Unchanged,
        };
        let feedback = refreshed.feedback.take();
        let frame = refreshed.running.frame;
        self.record_frame(index, refreshed, outcome, drawn, Some(presented));
        let output = &mut self.outputs[index];
        output.last_refresh = later(output.last_refresh, presented);
        let id = output.id;
        self.copy_captures(id, frame, presented);
        // Nothing to tell: no deadline, so that a frame nobody asked feedback for wakes nothing.
        if let Some(feedback) = feedback {
            self.outputs[index]
                .held_feedback
                .push((presented, feedback));
            self.clock.arm(Deadline::Presentation(id), presented.at);
        }
    }

    /// Output `index`'s refresh has no frame to show: its drawing failed.
    pub(crate) fn fail_refresh(&mut self, index: usize, mut refreshed: Refreshed) {
        let output = &mut self.outputs[index];
        let id = output.id;
        output.last_refresh = later(output.last_refresh, refreshed.running.aimed);
        if let Some(mut feedback) = refreshed.feedback.take() {
            feedback.discarded();
        }
        self.fail_captures(id, "its frame could not be drawn", Failure::ForNow);
        self.record_frame(index, refreshed, FrameOutcome::Failed, None, None);
    }

    /// Records output `index`'s frame in its seat's record (`frame_record.rs`), its refresh having
    /// ended with `outcome`. A constant cost, written in place.
    fn record_frame(
        &mut self,
        index: usize,
        refreshed: Refreshed,
        outcome: FrameOutcome,
        drawn: Option<Duration>,
        presented: Option<RefreshAt>,
    ) {
        let Refreshed {
            running,
            causes,
            inputs,
            commits,
            ..
        } = refreshed;
        let output = &mut self.outputs[index];
        if let Some(seat) = self.seats.iter_mut().find(|seat| seat.id == output.seat) {
            output.frames_recorded += 1;
            seat.record.frame(FrameRecord {
                id: running.frame,
                output: output.id,
                number: output.frames_recorded,
                outcome,
                causes: causes.causes(),
                inputs,
                commits,
                armed: running.armed,
                ran: running.ran,
                sampled: running.sample_at,
                drawn,
                aimed: running.aimed,
                presented,
            });
        }
        output.draw_causes.recycle(causes);
    }
}
