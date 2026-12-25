//! What happens while the GPU draws a frame, with the Vulkan renderer: the loop goes on, and an
//! output changes under its frame (`flights.rs`).

use std::time::{Duration, Instant};

use yuna::{
    CaptureSize, CaptureTarget, ClockMode, Compositor, Config, FrameOutcome, FrameRecord,
    HeldFrames, MAX_OUTPUTS, OutputMode, PageLimits, RendererKind,
};
use yuna_ipc::{Caller, Command};
use yuna_types::{OutputId, PixelRect, SeatId};

use crate::client::{Client, Feedback};
use crate::renderer::test_renderer;
use crate::x11_pairing::map_with_minimum;
use crate::x11_windows::{X11Seat, off, pump, rest};
use crate::{BLUE, RED, assert_rests, run_armed_deadlines};

const GREEN: u32 = 0xFF_00_FF_00;
const PATIENCE: Duration = Duration::from_secs(60);
/// A 4K output, whose frames lavapipe draws for longer than a test takes to act.
const WIDTH: u32 = 3840;
const HEIGHT: u32 = 2160;
/// A place inside the window, whatever its size here.
const INSIDE: PixelRect = PixelRect {
    x: 300,
    y: 300,
    width: 1,
    height: 1,
};

/// An agent's seat with a window on one large output.
struct Story {
    compositor: Compositor,
    seat: SeatId,
    output: OutputId,
    client: Client,
    window: usize,
}

fn mode(width: u32, height: u32, rate: f64, scale: f64) -> OutputMode {
    OutputMode::new(width, height, rate, scale).expect("a mode")
}

impl Story {
    /// None with GLES, which draws in the call.
    fn new(clock: ClockMode) -> Option<Story> {
        if test_renderer() == RendererKind::Gles {
            return None;
        }
        let mut compositor = Compositor::new(Config {
            outputs: Vec::new(),
            clock,
            listen: false,
            ..crate::checked()
        })
        .expect("the compositor starts");
        let seat = compositor.add_seat().expect("an agent's seat");
        let output = compositor
            .add_output(seat, mode(WIDTH, HEIGHT, 60.0, 1.0))
            .expect("the seat's output");
        let mut client = Client::connect_to(&mut compositor, seat);
        let window = client.open_window(&mut compositor);
        client.ack(window);
        Some(Story {
            compositor,
            seat,
            output,
            client,
            window,
        })
    }

    /// Commits the window filled with `colour`, without letting Yuna read it.
    fn commit(&mut self, colour: u32) {
        self.client.attach(self.window, 3000, 2000, colour);
        self.client.request_feedback(self.window);
        self.client.commit(self.window);
    }

    /// Draws the window filled with `colour`, a frame the GPU does not end until
    /// [`Story::let_it_end`].
    fn frame_in_flight(&mut self, colour: u32) {
        self.compositor.hold_frames(HeldFrames::InFlight);
        self.commit(colour);
        self.client.roundtrip(&mut self.compositor);
        run_armed_deadlines(&mut self.compositor);
        assert!(self.compositor.is_drawing(), "a frame is given to the GPU");
        self.client.roundtrip(&mut self.compositor);
    }

    /// Ends the frame in flight, then draws what it lets be armed.
    fn let_it_end(&mut self) {
        self.compositor.hold_frames(HeldFrames::Free);
        self.client.roundtrip(&mut self.compositor);
        run_armed_deadlines(&mut self.compositor);
        self.client.roundtrip(&mut self.compositor);
        assert!(!self.compositor.is_drawing());
    }

    fn shown(&mut self) -> Vec<u8> {
        self.compositor
            .read_pixels(self.output, INSIDE)
            .expect("drawn")
    }

    fn capture(&mut self) {
        let whole = CaptureTarget::Output {
            output: Some(self.output),
            region: None,
        };
        self.compositor
            .capture(self.seat, whole, CaptureSize::Physical)
            .expect("a capture is taken");
    }

    /// The colour of the one capture answered, inside the window.
    fn captured(&mut self) -> Vec<u8> {
        let mut captured = self.compositor.take_captures();
        let (_, capture) = captured.pop().expect("a capture is answered");
        assert!(captured.is_empty(), "one alone");
        let image = capture.expect("an image").image();
        let at = ((INSIDE.y * WIDTH + INSIDE.x) * 3) as usize;
        image[at..at + 3].to_vec()
    }

    fn feedback(&self) -> &[Feedback] {
        &self.client.window(self.window).feedback
    }

    /// The frames of the output recorded since its frame `after`.
    fn frames_since(&self, after: u64) -> Vec<FrameRecord> {
        frames_since(&self.compositor, self.seat, self.output, after).0
    }

    /// The number of the output's last frame.
    fn last_frame(&self) -> u64 {
        frames_since(&self.compositor, self.seat, self.output, 0).1
    }
}

/// The frames `output` recorded since its frame `after`, and the last one's number.
fn frames_since(
    compositor: &Compositor,
    seat: SeatId,
    output: OutputId,
    after: u64,
) -> (Vec<FrameRecord>, u64) {
    let limits = PageLimits {
        frames: 1000,
        records: 1000,
    };
    let page = compositor
        .frames(seat, output, after, limits)
        .expect("the frames");
    (page.frames.clone(), page.next)
}

/// `argb` as the renderer reads it back: red, green, blue, alpha.
fn rgba(argb: u32) -> Vec<u8> {
    let [blue, green, red, alpha] = argb.to_le_bytes();
    vec![red, green, blue, alpha]
}

/// On the real clock, the loop serves clients while the GPU draws: a request sent once the frame is
/// given is answered before it ends.
#[test]
fn a_client_is_answered_while_a_frame_is_drawn() {
    let Some(mut story) = Story::new(ClockMode::Real) else {
        return;
    };
    let until = Instant::now() + PATIENCE;
    let mut colours = [RED, BLUE].into_iter().cycle();
    loop {
        assert!(
            Instant::now() < until,
            "no request was answered while a frame was drawn"
        );
        story.commit(colours.next().expect("one of two"));
        story.client.send();
        while !story.compositor.is_drawing() {
            assert!(Instant::now() < until, "no frame is given to the GPU");
            story
                .compositor
                .dispatch(Some(Duration::from_millis(1)))
                .expect("the compositor dispatches");
        }
        story.client.roundtrip(&mut story.compositor);
        if story.compositor.is_drawing() {
            return;
        }
    }
}

/// On the real clock, frames follow one another: of the commits made while one is drawn, the last
/// shows; each is told presented, in order, or discarded for a newer; and Yuna then rests.
#[test]
fn what_changes_while_a_frame_is_drawn_shows_in_the_next() {
    let Some(mut story) = Story::new(ClockMode::Real) else {
        return;
    };
    let colours = [RED, GREEN, BLUE, RED, GREEN, BLUE];
    for colour in colours {
        story.commit(colour);
        story.client.roundtrip(&mut story.compositor);
    }
    let until = Instant::now() + PATIENCE;
    while story.feedback().len() < colours.len()
        || story.compositor.is_drawing()
        || story.compositor.next_deadline().is_some()
    {
        assert!(Instant::now() < until, "{:?}", story.feedback());
        story
            .compositor
            .dispatch(Some(Duration::from_millis(1)))
            .expect("the compositor dispatches");
        story.client.read_events();
    }
    assert_eq!(story.shown(), rgba(BLUE));
    let mut last = 0;
    for feedback in story.feedback() {
        if let Feedback::Presented { seq, .. } = feedback {
            assert!(*seq >= last, "{:?}", story.feedback());
            last = *seq;
        }
    }
    assert!(last > 0, "{:?}", story.feedback());
}

/// A capture asked while a frame is drawn shows that frame, and wakes no other; asked once
/// something newer waits, it shows the newer.
#[test]
fn a_capture_asked_while_a_frame_is_drawn_shows_the_newest() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    story.frame_in_flight(RED);
    let drawn = story.compositor.counters().frames_drawn;
    story.capture();
    assert!(story.compositor.take_captures().is_empty(), "not drawn yet");
    story.let_it_end();
    assert_eq!(story.captured(), rgba(RED)[..3]);
    assert_eq!(story.compositor.counters().frames_drawn, drawn + 1);

    story.frame_in_flight(BLUE);
    story.commit(GREEN);
    story.client.roundtrip(&mut story.compositor);
    story.capture();
    story.let_it_end();
    assert_eq!(story.captured(), rgba(GREEN)[..3]);
    assert_eq!(story.compositor.counters().frames_drawn, drawn + 3);
    assert_rests(&mut story.compositor);
}

/// An output given another size, then another scale, while a frame is drawn: that frame ends, its
/// feedback is told, and the output then shows the window in its new mode, drawn whole.
#[test]
fn an_output_resized_while_its_frame_is_drawn_shows_its_new_mode() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    for mode in [mode(1920, 1080, 60.0, 1.0), mode(1920, 1080, 60.0, 1.5)] {
        story.frame_in_flight(BLUE);
        story
            .compositor
            .configure_output(story.output, mode)
            .expect("the mode is taken");
        assert!(story.compositor.is_drawing(), "nothing waited for it");
        story.capture();
        story.let_it_end();
        story.let_it_end();
        assert_eq!(story.shown(), rgba(BLUE));
        let captured = story.compositor.take_captures();
        let [(_, Ok(capture))] = captured.as_slice() else {
            panic!("one capture answered: {captured:?}");
        };
        assert_eq!(
            (capture.mapping.width, capture.mapping.height),
            (1920, 1080)
        );
        // A corner no window covers is drawn too.
        let corner = story
            .compositor
            .read_pixels(story.output, PixelRect::pixel(1919, 1079))
            .expect("drawn");
        assert_eq!(corner[3], 255);
        assert_rests(&mut story.compositor);
        assert!(
            matches!(story.feedback().last(), Some(Feedback::Presented { .. })),
            "{:?}",
            story.feedback()
        );
        story
            .compositor
            .configure_output(story.output, self::mode(WIDTH, HEIGHT, 60.0, 1.0))
            .expect("the mode is taken back");
        story.let_it_end();
    }
}

/// An output given another rate while a frame is drawn: it is presented at the refresh it was
/// promised, and refreshes go on counting from there.
#[test]
fn a_frame_drawn_as_the_rate_changes_keeps_its_refresh() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    for rate in [144.0, 60.0] {
        story.frame_in_flight(BLUE);
        story
            .compositor
            .configure_output(story.output, mode(WIDTH, HEIGHT, rate, 1.0))
            .expect("the rate is taken");
        story.let_it_end();
        story.commit(GREEN);
        story.client.roundtrip(&mut story.compositor);
        run_armed_deadlines(&mut story.compositor);
        story.client.roundtrip(&mut story.compositor);
        let mut last = None;
        for feedback in story.feedback() {
            let &Feedback::Presented { seq, time, .. } = feedback else {
                panic!("{:?}", story.feedback());
            };
            if let Some((last_seq, last_time)) = last {
                assert!(seq > last_seq, "{:?}", story.feedback());
                assert!(time > last_time, "{:?}", story.feedback());
            }
            last = Some((seq, time));
        }
        assert_rests(&mut story.compositor);
    }
}

/// A frame drawn as its output's rate changes is presented at the refresh it aimed at, and the next
/// one a period of the new rate after it at the soonest (ADR-0226).
#[test]
fn a_frame_drawn_as_the_rate_changes_is_presented_where_it_aimed() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    story.frame_in_flight(RED);
    story.let_it_end();
    for rate in [144.0, 60.0, 240.0, 30.0] {
        // Idle, just after a refresh: the frame is drawn at once, most of a period before the
        // refresh it aims at.
        story
            .compositor
            .advance(Duration::from_millis(105))
            .expect("the manual clock moves");
        let before = story.last_frame();
        story.frame_in_flight(BLUE);
        story
            .compositor
            .configure_output(story.output, mode(WIDTH, HEIGHT, rate, 1.0))
            .expect("the rate is taken");
        story.let_it_end();
        story.commit(RED);
        story.client.roundtrip(&mut story.compositor);
        run_armed_deadlines(&mut story.compositor);
        let frames = story.frames_since(before);
        assert_eq!(frames[0].presented, Some(frames[0].aimed), "to {rate} Hz");
        assert!(frames.len() > 1, "to {rate} Hz: {frames:?}");
        let period = Duration::from_secs_f64(1.0 / rate);
        for pair in frames.windows(2) {
            let (Some(one), Some(next)) = (pair[0].presented, pair[1].presented) else {
                panic!("to {rate} Hz: {frames:?}");
            };
            let a_period_later = next.at + Duration::from_micros(1) >= one.at + period;
            assert!(
                next == one || (next.seq > one.seq && a_period_later),
                "to {rate} Hz: {frames:?}"
            );
        }
    }
}

/// On the real clock, a loop that learns a frame's end two seconds late records when the GPU ended it,
/// and arms the refresh that waited as of then.
#[test]
fn a_frame_ends_when_the_gpu_says() {
    let Some(mut story) = Story::new(ClockMode::Real) else {
        return;
    };
    let draw = |story: &mut Story, colour| {
        story.commit(colour);
        story.client.roundtrip(&mut story.compositor);
    };
    let dispatch_until = |story: &mut Story, done: fn(&Compositor) -> bool| {
        let until = Instant::now() + PATIENCE;
        while !done(&story.compositor) {
            assert!(Instant::now() < until, "it never comes");
            story
                .compositor
                .dispatch(Some(Duration::from_millis(1)))
                .expect("the compositor dispatches");
        }
    };
    let at_rest = |yuna: &Compositor| !yuna.is_drawing() && yuna.next_deadline().is_none();
    draw(&mut story, RED);
    dispatch_until(&mut story, at_rest);
    let before = story.last_frame();
    story.compositor.hold_frames(HeldFrames::InFlight);
    draw(&mut story, BLUE);
    dispatch_until(&mut story, Compositor::is_drawing);
    // What the refresh that waits draws.
    draw(&mut story, RED);
    std::thread::sleep(Duration::from_secs(2));
    let learned = story.compositor.now();
    story.compositor.hold_frames(HeldFrames::Free);
    dispatch_until(&mut story, at_rest);

    let frames = story.frames_since(before);
    let long_before = learned.saturating_sub(Duration::from_millis(500));
    let drawn = frames[0].drawn.expect("a frame drawn");
    assert!(drawn < long_before, "by the loop, not the GPU: {frames:?}");
    let armed = frames[1].armed;
    assert!(armed < long_before, "as the loop learned it: {frames:?}");
    assert!(armed >= drawn, "before the end it waited for: {frames:?}");
}

/// A refresh asked long before the end of the frame it waits for is armed as of that end, not before.
#[test]
fn a_refresh_that_waited_is_armed_as_of_the_end_it_waited_for() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    let before = story.last_frame();
    story.frame_in_flight(BLUE);
    story.commit(RED);
    story.client.roundtrip(&mut story.compositor);
    story
        .compositor
        .advance(Duration::from_millis(100))
        .expect("the manual clock moves");
    let ended = story.compositor.now();
    story.let_it_end();
    let frames = story.frames_since(before);
    assert_eq!(frames[0].drawn, Some(ended), "{frames:?}");
    assert_eq!(frames[1].armed, ended, "{frames:?}");
}

/// The arrangement a refresh makes may arm that same output's next one, its frame not given yet:
/// here an X11 window's minimum is bounded again as its output grows. That next refresh waits for the
/// frame, fails none, and the picture at rest is the arrangement.
#[test]
fn a_refresh_armed_by_the_one_before_waits_for_its_frame() {
    if test_renderer() == RendererKind::Gles {
        return;
    }
    let small = mode(1280, 720, 60.0, 1.5);
    let mut seat = X11Seat::new("armed-by-itself", &[small], ClockMode::Manual, off());
    let client = seat.client();
    let (client, _) = map_with_minimum(&mut seat.compositor, client, "minimum", (2880, 1620));
    let until = Instant::now() + PATIENCE;
    while seat.compositor.windows().is_empty() {
        assert!(Instant::now() < until, "the window never opens");
        pump(&mut seat.compositor);
    }
    rest(&mut seat);
    let output = seat.outputs[0];
    let (_, before) = frames_since(&seat.compositor, seat.seat, output, 0);
    seat.compositor.hold_frames(HeldFrames::InFlight);
    seat.compositor
        .configure_output(output, mode(2880, 1620, 60.0, 1.5))
        .expect("the mode is taken");
    run_armed_deadlines(&mut seat.compositor);
    assert!(seat.compositor.is_drawing());
    seat.compositor.hold_frames(HeldFrames::Free);
    run_armed_deadlines(&mut seat.compositor);
    let (frames, _) = frames_since(&seat.compositor, seat.seat, output, before);
    assert!(
        frames.iter().all(|f| f.outcome != FrameOutcome::Failed),
        "none is overdue: {frames:?}"
    );
    let drawn = seat.compositor.drawn(output)[0].rect;
    assert_eq!(Some(drawn), seat.compositor.windows()[0].place);
    drop(client);
}

/// A window's capture is cut where the window was when its frame was given, though another output's new
/// size moves its own output meanwhile.
#[test]
fn a_window_is_captured_where_its_frame_was_drawn() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    let full_hd = mode(1920, 1080, 60.0, 1.0);
    let right = story
        .compositor
        .add_output(story.seat, full_hd)
        .expect("an output on the right");
    story
        .compositor
        .command(Caller::on_seat(story.seat), Command::FocusOutput(right))
        .expect("it takes the focus");
    let window = story.client.open_window(&mut story.compositor);
    story.client.ack(window);
    story.compositor.hold_frames(HeldFrames::InFlight);
    story.client.attach(window, 936, 1048, BLUE);
    story.client.commit(window);
    story.client.roundtrip(&mut story.compositor);
    run_armed_deadlines(&mut story.compositor);
    let id = story.compositor.windows()[0].id;
    story
        .compositor
        .capture(story.seat, CaptureTarget::Window(id), CaptureSize::Physical)
        .expect("a capture is taken");
    story
        .compositor
        .configure_output(story.output, full_hd)
        .expect("the left output's size is taken");
    story.compositor.hold_frames(HeldFrames::Free);
    let captured = story.compositor.take_captures();
    let [(_, Ok(capture))] = captured.as_slice() else {
        panic!("one capture answered: {captured:?}");
    };
    let image = capture.image();
    assert_eq!(image.len(), 936 * 1048 * 3);
    let (pixels, _) = image.as_chunks::<3>();
    assert!(pixels.iter().all(|pixel| *pixel == [0, 0, 255]));
}

/// Outputs that come and go while the GPU ends nothing leave it 32 frames at most. Past them, windows
/// are called back and none is drawn; the output is drawn once the GPU has ended some.
#[test]
fn a_gpu_that_ends_nothing_holds_a_bounded_number_of_frames() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    let small = || mode(64, 64, 60.0, 1.0);
    story
        .compositor
        .configure_output(story.output, small())
        .expect("the mode is taken");
    story.commit(RED);
    story.client.roundtrip(&mut story.compositor);
    run_armed_deadlines(&mut story.compositor);
    story.compositor.hold_frames(HeldFrames::Overdue);
    for _ in 0..3 {
        let seat = story.compositor.add_seat().expect("a seat");
        for _ in 1..MAX_OUTPUTS {
            story
                .compositor
                .add_output(seat, small())
                .expect("an output");
        }
        run_armed_deadlines(&mut story.compositor);
        story.compositor.remove_seat(seat).expect("the seat goes");
    }
    assert_eq!(story.compositor.frames_out(), 2 * MAX_OUTPUTS);

    story.client.request_frame(story.window);
    story.commit(BLUE);
    story.client.roundtrip(&mut story.compositor);
    run_armed_deadlines(&mut story.compositor);
    story.client.roundtrip(&mut story.compositor);
    assert_eq!(story.client.window(story.window).frames.len(), 1);
    assert_eq!(story.compositor.frames_out(), 2 * MAX_OUTPUTS);
    story.let_it_end();
    assert_eq!(story.compositor.frames_out(), 0);
    let shown = story
        .compositor
        .read_pixels(story.output, PixelRect::pixel(32, 32))
        .expect("drawn");
    assert_eq!(shown, rgba(BLUE));
    assert_rests(&mut story.compositor);
}

/// An output removed while its frame is drawn goes, its feedback discarded; the seat's other output
/// goes on, and once the client left nothing of what the frame held is kept.
#[test]
fn an_output_removed_while_its_frame_is_drawn_leaves_nothing() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    story
        .compositor
        .add_output(story.seat, mode(1920, 1080, 60.0, 1.0))
        .expect("another output");
    story.frame_in_flight(RED);
    story
        .compositor
        .remove_output(story.output)
        .expect("the output goes");
    story.client.roundtrip(&mut story.compositor);
    assert_eq!(story.feedback().last(), Some(&Feedback::Discarded));
    drop(story.client);
    story.compositor.hold_frames(HeldFrames::Free);
    for _ in 0..3 {
        story
            .compositor
            .dispatch(Some(Duration::ZERO))
            .expect("the compositor dispatches");
        run_armed_deadlines(&mut story.compositor);
    }
    assert_eq!(story.compositor.texture_bytes(), Some(0));
    assert_rests(&mut story.compositor);
}

/// Two outputs each have a frame in flight: a commit on one waits for its own alone, both frames are
/// told presented, and a seat closed under a third leaves nothing.
#[test]
fn each_output_has_a_frame_of_its_own_in_flight() {
    let Some(mut story) = Story::new(ClockMode::Manual) else {
        return;
    };
    let other = story.compositor.add_seat().expect("another seat");
    story
        .compositor
        .add_output(
            other,
            mode(1920, 1080, 60.0, 1.0).with_vrr(24.0).expect("a range"),
        )
        .expect("its output");
    let mut second = Client::connect_to(&mut story.compositor, other);
    let window = second.open_window(&mut story.compositor);
    second.ack(window);
    let show = |second: &mut Client, colour| {
        second.attach(window, 800, 600, colour);
        second.request_feedback(window);
        second.commit(window);
    };
    show(&mut second, GREEN);
    second.roundtrip(&mut story.compositor);
    story.frame_in_flight(RED);
    let drawn = story.compositor.counters().frames_drawn;
    show(&mut second, BLUE);
    second.roundtrip(&mut story.compositor);
    run_armed_deadlines(&mut story.compositor);
    assert_eq!(story.compositor.counters().frames_drawn, drawn);
    story.let_it_end();
    second.roundtrip(&mut story.compositor);
    assert_eq!(story.compositor.counters().frames_drawn, drawn + 3);
    let told = &second.window(window).feedback;
    assert_eq!(told.len(), 2);
    assert!(
        told.iter()
            .all(|told| matches!(told, Feedback::Presented { .. })),
        "{told:?}"
    );
    assert_eq!(story.shown(), rgba(RED));

    show(&mut second, RED);
    second.roundtrip(&mut story.compositor);
    story.compositor.hold_frames(HeldFrames::InFlight);
    run_armed_deadlines(&mut story.compositor);
    assert!(story.compositor.is_drawing());
    story.compositor.remove_seat(other).expect("the seat goes");
    drop(second);
    story.let_it_end();
    assert_rests(&mut story.compositor);
}
