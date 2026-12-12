//! A seat's record of its frames, and of the inputs and commits between them
//! ([ADR-0155](../../../docs/adr/0155-a-frames-identity-an-opaque-id-numbered-rings-and-a-frames-tool.md)).
//!
//! Each seat keeps three rings, each of a fixed number of records allocated when the seat is
//! made and written in place over the oldest once full: its inputs, its clients' commits, and its
//! outputs' frames. A record costs a constant amount to write and allocates nothing: the record
//! adds no allocation to a frame.
//!
//! - An input: when Yuna delivered it, the device it came from, what it was, and the MCP call
//!   that sent it, if any.
//! - A commit: when, by which client, of which surface and window, and whether it brought
//!   something new, a buffer attached or removed.
//! - A frame: its [`FrameId`], its output, what its refresh did, its causes, the inputs and
//!   commits it covers, when its refresh was armed and ran, when it was drawn, the refresh it
//!   aimed at and the one it was presented at.
//!
//! A frame covers the inputs and commits its seat recorded since its output's frame before it:
//! an order, not a causality. Wayland carries no id from an input to the commit a client makes
//! after it, so which input caused which commit is not knowable.
//!
//! A seat's rings, full, hold under half a MiB, reserved when the seat is made and touched as
//! records are written.
//!
//! Inputs and commits are numbered per seat, frames per output, each from 1. A reader keeps a
//! frame's number as its cursor, and is told what the rings dropped after it
//! ([`SeatRecord::page`]).

use std::ops::Range;
use std::time::Duration;

use yuna_types::{OutputId, WindowId};

use crate::output::RefreshAt;
use crate::rest::Causes;

/// A frame's identity: an opaque number it takes when its output's refresh is first armed, and
/// keeps when that refresh is aimed again. No two frames of one compositor share one; it tells
/// neither their order nor their count. At Stage 2b it goes into the KMS commit's user data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameId(pub u64);

/// How many inputs a seat keeps: a quarter of a second of an 8,000 Hz pointer, eight seconds of
/// 256 MCP calls a second.
pub const KEPT_INPUTS: usize = 2_048;

/// How many commits a seat keeps: four seconds of two clients drawing at 240 Hz, each window with
/// a subsurface.
pub const KEPT_COMMITS: usize = 2_048;

/// How many frames a seat keeps, its outputs' together: four seconds of one output at 240 Hz.
pub const KEPT_FRAMES: usize = 1_024;

/// An input a seat's clients were sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputRecord {
    /// Its number among its seat's inputs, from 1.
    pub number: u64,
    /// When Yuna delivered it, on its clock.
    pub time: Duration,
    /// Where it came from.
    pub device: InputDevice,
    /// What it was.
    pub kind: InputKind,
    /// The MCP call that sent it, as `yuna mcp` numbers its input calls; none for any other.
    pub call: Option<u64>,
}

/// Where an input came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputDevice {
    /// The seat's own keyboard and pointer, which the compositor's caller drives: MCP's tools, a
    /// test.
    Seat,
    /// A virtual keyboard or pointer of the client of this number, through
    /// `zwp_virtual_keyboard_v1` or `zwlr_virtual_pointer_v1`.
    Virtual {
        /// The client's number in the rest auditor (`rest.rs`).
        client: u64,
    },
}

/// What an input was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// The pointer moved.
    Motion,
    /// A pointer's button was pressed or released.
    Button,
    /// The wheel or another axis scrolled.
    Scroll,
    /// A key was pressed or released.
    Key,
    /// A virtual keyboard set its modifiers.
    Modifiers,
    /// Text was typed through an injected keymap, or committed or composed in a text field.
    Text,
}

impl InputKind {
    /// Its name, as MCP gives it.
    pub fn name(self) -> &'static str {
        match self {
            InputKind::Motion => "motion",
            InputKind::Button => "button",
            InputKind::Scroll => "scroll",
            InputKind::Key => "key",
            InputKind::Modifiers => "modifiers",
            InputKind::Text => "text",
        }
    }
}

/// A commit of a surface of a seat's client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitRecord {
    /// Its number among its seat's commits, from 1.
    pub number: u64,
    /// When Yuna applied it, on its clock.
    pub time: Duration,
    /// Its client's number in the rest auditor (`rest.rs`).
    pub client: u64,
    /// The surface committed, by its id in its client's protocol.
    pub surface: u32,
    /// The window whose surface tree it is in, when it is a mapped window's.
    pub window: Option<WindowId>,
    /// Whether it brought something new to draw: a buffer attached or removed in the tree it
    /// applied.
    pub content: bool,
}

/// One refresh of an output: a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRecord {
    /// Its identity.
    pub id: FrameId,
    /// The output it refreshed.
    pub output: OutputId,
    /// Its number among its output's frames, from 1.
    pub number: u64,
    /// What its refresh did.
    pub outcome: FrameOutcome,
    /// Why it was drawn: what armed its refresh, or joined it.
    pub causes: Causes,
    /// The numbers of the seat's inputs it covers, those since its output's frame before.
    pub inputs: Range<u64>,
    /// The numbers of the seat's commits it covers.
    pub commits: Range<u64>,
    /// When its refresh was first armed, when its [`FrameId`] was taken.
    pub armed: Duration,
    /// When its refresh ran: its deadline, as last aimed.
    pub ran: Duration,
    /// The time its frame sampled its output's motion at: when it is shown if on time.
    pub sampled: Duration,
    /// When its drawing ended: none when nothing was drawn.
    pub drawn: Option<Duration>,
    /// The refresh it aimed at.
    pub aimed: RefreshAt,
    /// The refresh its frame was shown from: the one it aimed at when on time, a later one when
    /// late; none when its drawing failed and nothing new was shown.
    pub presented: Option<RefreshAt>,
}

impl FrameRecord {
    /// Whether it was shown after the refresh it aimed at.
    pub fn is_late(&self) -> bool {
        self.presented
            .is_some_and(|presented| presented.seq > self.aimed.seq)
    }
}

/// What a frame's refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    /// It drew the output.
    Drawn,
    /// Nothing was damaged: the output shows its frame before, which the clients' content
    /// updates are presented with.
    Unchanged,
    /// The renderer failed: the output still shows its frame before, and the content updates
    /// were discarded.
    Failed,
}

impl FrameOutcome {
    /// Its name, as MCP gives it.
    pub fn name(self) -> &'static str {
        match self {
            FrameOutcome::Drawn => "drawn",
            FrameOutcome::Unchanged => "unchanged",
            FrameOutcome::Failed => "failed",
        }
    }
}

/// The most one read of a seat's record gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageLimits {
    /// Frames, at most; one at least is given when one comes after the cursor.
    pub frames: usize,
    /// Inputs, and commits, at most each.
    pub records: usize,
}

/// One read of an output's frames after a cursor, with the inputs and commits they cover.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FramePage {
    /// The output's frames after the cursor, oldest first, as many as the limits take.
    pub frames: Vec<FrameRecord>,
    /// The inputs those frames cover that the seat's ring keeps, oldest first.
    pub inputs: Vec<InputRecord>,
    /// The commits those frames cover that the seat's ring keeps, oldest first.
    pub commits: Vec<CommitRecord>,
    /// The cursor of the next read: the last frame's number given, or the output's newest when
    /// none is.
    pub next: u64,
    /// The output's frames after the cursor that the seat's ring dropped.
    pub missed: u64,
    /// The inputs the frames given cover that the seat's ring dropped.
    pub missed_inputs: u64,
    /// The commits the frames given cover that the seat's ring dropped.
    pub missed_commits: u64,
    /// The inputs left out to keep within the limits: the earliest of the first frame's, when
    /// that frame alone covers more than the limit.
    pub left_out_inputs: u64,
    /// The commits left out, as the inputs are.
    pub left_out_commits: u64,
}

/// A seat's three rings.
#[derive(Debug)]
pub(crate) struct SeatRecord {
    inputs: Ring<InputRecord, KEPT_INPUTS>,
    commits: Ring<CommitRecord, KEPT_COMMITS>,
    frames: Ring<FrameRecord, KEPT_FRAMES>,
}

impl SeatRecord {
    /// Empty rings, their room allocated now.
    pub(crate) fn new() -> SeatRecord {
        SeatRecord {
            inputs: Ring::new(),
            commits: Ring::new(),
            frames: Ring::new(),
        }
    }

    /// The number the seat's next input takes.
    pub(crate) fn next_input(&self) -> u64 {
        self.inputs.next_number()
    }

    /// The number the seat's next commit takes.
    pub(crate) fn next_commit(&self) -> u64 {
        self.commits.next_number()
    }

    /// Records an input delivered at `time`.
    pub(crate) fn input(
        &mut self,
        time: Duration,
        device: InputDevice,
        kind: InputKind,
        call: Option<u64>,
    ) {
        let number = self.inputs.next_number();
        self.inputs.push(InputRecord {
            number,
            time,
            device,
            kind,
            call,
        });
    }

    /// Records a commit applied at `time`.
    pub(crate) fn commit(
        &mut self,
        time: Duration,
        client: u64,
        surface: u32,
        window: Option<WindowId>,
        content: bool,
    ) {
        let number = self.commits.next_number();
        self.commits.push(CommitRecord {
            number,
            time,
            client,
            surface,
            window,
            content,
        });
    }

    /// Records a frame of one of the seat's outputs.
    pub(crate) fn frame(&mut self, frame: FrameRecord) {
        self.frames.push(frame);
    }

    /// The frames of `output` after the one numbered `after`, with the inputs and commits they
    /// cover, within `limits`; `recorded` is how many frames the output has recorded, its
    /// newest's number. Frames are given in order while the inputs and commits they cover stay
    /// within the limit; a frame that would pass it ends the read before it, unless it is the
    /// first, whose earliest records are then left out, and counted.
    pub(crate) fn page(
        &self,
        output: OutputId,
        after: u64,
        recorded: u64,
        limits: PageLimits,
    ) -> FramePage {
        let kept = self.frames.iter().filter(|frame| frame.output == output);
        let mut page = FramePage {
            missed: match kept.clone().next() {
                Some(oldest) => oldest.number.saturating_sub(after.saturating_add(1)),
                None => recorded.saturating_sub(after),
            },
            ..FramePage::default()
        };
        let mut inputs: Option<Range<u64>> = None;
        let mut commits: Option<Range<u64>> = None;
        // One frame at least, so that a read always moves on.
        let most = limits.frames.max(1);
        for frame in kept.filter(|frame| frame.number > after) {
            if page.frames.len() == most {
                break;
            }
            let more_inputs = joined(&inputs, &frame.inputs);
            let more_commits = joined(&commits, &frame.commits);
            let fits = self.inputs.kept_in(&more_inputs) <= limits.records as u64
                && self.commits.kept_in(&more_commits) <= limits.records as u64;
            if !fits && !page.frames.is_empty() {
                break;
            }
            inputs = Some(more_inputs);
            commits = Some(more_commits);
            page.frames.push(frame.clone());
        }
        page.next = page.frames.last().map_or(recorded, |frame| frame.number);
        if let Some(range) = inputs {
            (page.inputs, page.missed_inputs, page.left_out_inputs) =
                self.inputs.read(&range, limits.records);
        }
        if let Some(range) = commits {
            (page.commits, page.missed_commits, page.left_out_commits) =
                self.commits.read(&range, limits.records);
        }
        page
    }
}

/// `range` extended to the end of `next`, which follows it; `next` alone when there is none.
fn joined(range: &Option<Range<u64>>, next: &Range<u64>) -> Range<u64> {
    match range {
        Some(range) => range.start..next.end.max(range.end),
        None => next.clone(),
    }
}

/// `N` records numbered from 1 in the order written: the newest `N` are kept, each new one
/// written in place over the oldest once it is full. Its room is allocated when it is made.
#[derive(Debug)]
struct Ring<T, const N: usize> {
    /// Record `n` at index `(n - 1) % N`.
    kept: Vec<T>,
    /// How many were written: the newest's number.
    written: u64,
}

impl<T: Clone, const N: usize> Ring<T, N> {
    fn new() -> Ring<T, N> {
        Ring {
            kept: Vec::with_capacity(N),
            written: 0,
        }
    }

    fn next_number(&self) -> u64 {
        self.written + 1
    }

    fn index(number: u64) -> usize {
        // Below N, so it fits.
        ((number - 1) % N as u64) as usize
    }

    fn push(&mut self, record: T) {
        if self.kept.len() < N {
            self.kept.push(record);
        } else {
            self.kept[Self::index(self.written + 1)] = record;
        }
        self.written += 1;
    }

    /// The oldest kept's number: those before it were dropped. One past the newest when none
    /// is kept.
    fn oldest(&self) -> u64 {
        self.written - self.kept.len() as u64 + 1
    }

    fn get(&self, number: u64) -> Option<&T> {
        (number >= self.oldest() && number <= self.written).then(|| &self.kept[Self::index(number)])
    }

    /// The records kept, the oldest first.
    fn iter(&self) -> impl Iterator<Item = &T> + Clone {
        (self.oldest()..=self.written).map(|number| &self.kept[Self::index(number)])
    }

    /// How many of the records numbered in `numbers` are kept.
    fn kept_in(&self, numbers: &Range<u64>) -> u64 {
        let start = numbers.start.max(self.oldest());
        let end = numbers.end.min(self.written + 1);
        end.saturating_sub(start)
    }

    /// The records numbered in `numbers` that are kept, the last `limit` of them; how many were
    /// dropped before they were read, and how many kept were left out for the limit.
    fn read(&self, numbers: &Range<u64>, limit: usize) -> (Vec<T>, u64, u64) {
        let missed = numbers.end.min(self.oldest()).saturating_sub(numbers.start);
        let kept = self.kept_in(numbers);
        let left_out = kept.saturating_sub(limit as u64);
        let first = numbers.start.max(self.oldest()) + left_out;
        let records = (first..numbers.end)
            .filter_map(|number| self.get(number).cloned())
            .collect();
        (records, missed, left_out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::{Cause, DrawCause, PendingCauses};

    const OUTPUT: OutputId = OutputId(1);
    const OTHER: OutputId = OutputId(2);

    fn refresh(seq: u64) -> RefreshAt {
        RefreshAt {
            seq,
            at: Duration::from_millis(4 * seq),
        }
    }

    /// A frame of `output`, its number `number`, that covers the inputs and commits from
    /// `first` to before `end`.
    fn frame(output: OutputId, number: u64, first: u64, end: u64) -> FrameRecord {
        let mut causes = PendingCauses::default();
        causes.note(DrawCause::Commit(Some(1)));
        FrameRecord {
            id: FrameId(1000 + number),
            output,
            number,
            outcome: FrameOutcome::Drawn,
            causes: causes.causes(),
            inputs: first..end,
            commits: first..end,
            armed: Duration::from_millis(4 * number),
            ran: Duration::from_millis(4 * number + 1),
            sampled: Duration::from_millis(4 * number),
            drawn: Some(Duration::from_millis(4 * number + 2)),
            aimed: refresh(number),
            presented: Some(refresh(number)),
        }
    }

    /// A record with `frames` frames of [`OUTPUT`], each covering `per_frame` inputs and
    /// commits.
    fn recorded(frames: u64, per_frame: u64) -> SeatRecord {
        let mut record = SeatRecord::new();
        for number in 1..=frames {
            let first = record.next_input();
            for _ in 0..per_frame {
                record.input(Duration::ZERO, InputDevice::Seat, InputKind::Motion, None);
                record.commit(Duration::ZERO, 1, 3, None, true);
            }
            record.frame(frame(OUTPUT, number, first, record.next_input()));
        }
        record
    }

    const WIDE: PageLimits = PageLimits {
        frames: 64,
        records: 256,
    };

    #[test]
    fn a_ring_keeps_the_newest_and_numbers_them_from_one() {
        let mut ring: Ring<u64, 4> = Ring::new();
        assert_eq!((ring.oldest(), ring.next_number()), (1, 1));
        assert_eq!(ring.iter().count(), 0);
        for number in 1..=6 {
            ring.push(number * 10);
        }
        assert_eq!(ring.oldest(), 3);
        assert_eq!(
            ring.iter().copied().collect::<Vec<_>>(),
            vec![30, 40, 50, 60]
        );
        assert_eq!(
            (ring.get(2), ring.get(3), ring.get(6), ring.get(7)),
            (None, Some(&30), Some(&60), None)
        );
        assert_eq!(ring.kept_in(&(1..7)), 4);
        assert_eq!(ring.read(&(1..7), 3), (vec![40, 50, 60], 2, 1));
        assert_eq!(ring.read(&(5..6), 3), (vec![50], 0, 0));
    }

    #[test]
    fn a_ring_allocates_its_room_once() {
        let mut ring: Ring<u64, 8> = Ring::new();
        let room = ring.kept.as_ptr();
        for number in 0..100 {
            ring.push(number);
        }
        assert_eq!(ring.kept.as_ptr(), room);
        assert_eq!(ring.kept.len(), 8);
    }

    #[test]
    fn a_page_gives_the_frames_after_the_cursor_with_their_records() {
        let record = recorded(5, 2);
        let page = record.page(OUTPUT, 3, 5, WIDE);
        let numbers: Vec<u64> = page.frames.iter().map(|frame| frame.number).collect();
        assert_eq!(numbers, vec![4, 5]);
        assert_eq!(page.next, 5);
        assert_eq!(page.missed, 0);
        let inputs: Vec<u64> = page.inputs.iter().map(|input| input.number).collect();
        assert_eq!(inputs, vec![7, 8, 9, 10]);
        assert_eq!(page.commits.len(), 4);
        assert!(page.frames[0].causes.contains(Cause::Commit));

        let newest = record.page(OUTPUT, 5, 5, WIDE);
        assert_eq!((newest.frames.len(), newest.next, newest.missed), (0, 5, 0));
        assert!(newest.inputs.is_empty());
    }

    #[test]
    fn a_cursor_older_than_the_ring_is_told_what_it_missed() {
        let total = KEPT_FRAMES as u64 + 10;
        let record = recorded(total, 0);
        let page = record.page(OUTPUT, 4, total, WIDE);
        assert_eq!(page.missed, 6);
        assert_eq!(page.frames[0].number, 11);
        assert_eq!(page.frames.len(), WIDE.frames);
    }

    #[test]
    fn records_the_rings_dropped_are_counted_missed() {
        // Each frame covers 3 inputs: the ring keeps the last 2,048, 682 frames' and a third.
        let record = recorded(800, 3);
        let page = record.page(OUTPUT, 117, 800, WIDE);
        assert_eq!(page.frames[0].number, 118);
        // Frame 118 covers inputs 352 to 354; the ring keeps from 353 on.
        assert_eq!(page.missed_inputs, 1);
        assert_eq!(page.inputs[0].number, 353);
        assert_eq!(page.missed_commits, 1);
    }

    #[test]
    fn a_page_ends_before_a_frame_whose_records_pass_the_limit() {
        let record = recorded(10, 30);
        let limits = PageLimits {
            frames: 64,
            records: 100,
        };
        let page = record.page(OUTPUT, 0, 10, limits);
        assert_eq!(page.frames.len(), 3);
        assert_eq!(page.inputs.len(), 90);
        assert_eq!(page.next, 3);
        assert_eq!((page.left_out_inputs, page.left_out_commits), (0, 0));
    }

    #[test]
    fn a_first_frame_past_the_limit_comes_with_its_latest_records() {
        let record = recorded(2, 300);
        let page = record.page(OUTPUT, 0, 2, WIDE);
        assert_eq!(page.frames.len(), 1);
        assert_eq!(page.inputs.len(), 256);
        assert_eq!(page.left_out_inputs, 44);
        assert_eq!(page.inputs[0].number, 45);
        assert_eq!(page.inputs.last().map(|input| input.number), Some(300));
        assert_eq!(page.left_out_commits, 44);
    }

    #[test]
    fn another_outputs_frames_are_not_given() {
        let mut record = SeatRecord::new();
        record.frame(frame(OUTPUT, 1, 1, 1));
        record.frame(frame(OTHER, 1, 1, 1));
        record.frame(frame(OUTPUT, 2, 1, 1));
        let page = record.page(OUTPUT, 0, 2, WIDE);
        let ids: Vec<(OutputId, u64)> = page
            .frames
            .iter()
            .map(|frame| (frame.output, frame.number))
            .collect();
        assert_eq!(ids, vec![(OUTPUT, 1), (OUTPUT, 2)]);
        let other = record.page(OTHER, 0, 1, WIDE);
        assert_eq!(other.frames.len(), 1);
    }

    #[test]
    fn an_output_with_none_of_its_frames_kept_misses_them_all() {
        let mut record = SeatRecord::new();
        for number in 1..=(KEPT_FRAMES as u64) {
            record.frame(frame(OTHER, number, 1, 1));
        }
        let page = record.page(OUTPUT, 3, 12, WIDE);
        assert_eq!((page.frames.len(), page.missed, page.next), (0, 9, 12));
    }

    /// A seat's rings, full, hold less than half a MiB: the bound of ADR-0155's record in bytes.
    #[test]
    fn a_seats_rings_hold_under_half_a_mib() {
        let bytes = KEPT_INPUTS * std::mem::size_of::<InputRecord>()
            + KEPT_COMMITS * std::mem::size_of::<CommitRecord>()
            + KEPT_FRAMES * std::mem::size_of::<FrameRecord>();
        eprintln!("a seat's rings: {bytes} bytes");
        assert!(bytes < 512 << 10, "{bytes} bytes");
    }

    #[test]
    fn a_late_frame_is_presented_after_the_refresh_it_aimed_at() {
        let mut late = frame(OUTPUT, 1, 1, 1);
        assert!(!late.is_late());
        late.presented = Some(refresh(2));
        assert!(late.is_late());
        late.presented = None;
        assert!(!late.is_late());
    }
}
