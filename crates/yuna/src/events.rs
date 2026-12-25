//! The compositor's events
//! ([ADR-0153](../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)):
//! marks where what an event tells changes, and the build that turns them into
//! `yuna_ipc::Event`s, the one place that makes them.
//!
//! Nothing is marked, kept or built until someone watches (`Compositor::watch_events`): the MCP
//! server watches from its start; in `yuna --headless`, the IPC socket's server watches while one
//! of its connections subscribes, and ends its watch (`Compositor::unwatch_events`) when the last
//! leaves, which drops the marks and what was told: a watch begun again marks every window,
//! output and workspace there is then, as the first did. Unwatched, each change point costs one
//! test of an `Option`; a command reads nothing for the events ([`EventMarks::watching`]).
//!
//! **Marks.** Each change point calls in here with what changed, never a description:
//!
//! - a window opened (`shell.rs`, `State::map`) or closed (`State::close`); one that closes
//!   before a build told it opened is read at its close, so that the build tells it opened then
//!   closed;
//! - its title or application id (`shell.rs`'s `title_changed` and `app_id_changed`, and
//!   `xwayland/windows.rs`'s `x11_properties_changed`), and whether it answers pings
//!   (`xwayland/answers.rs`);
//! - where it rests: the arrangement (`frames.rs`, `State::arrange`) marks each window whose
//!   [`Placed`] rectangle or workspace changed, or that came into or left an output's
//!   arrangement; a window shown on another output, or on none (`State::move_to_output`,
//!   `State::drop_output`); the window a command moves to a workspace, to an output or along its
//!   strip, and the windows of a workspace that loses its name ([`moved_by`], read before
//!   `command.rs` runs the command);
//! - whether it floats, is fullscreen or is minimised, where the window itself is asked to: a
//!   command that floats, tiles or makes fullscreen ([`moved_by`] again), a client's fullscreen
//!   (`shell.rs`'s `request_fullscreen`, `xwayland/windows.rs`'s `x11_state_request`), and
//!   minimising, whoever asks (`State::minimise_window`);
//! - an output added, configured, moved or removed (`output.rs`);
//! - that a workspace may have been added, renamed, moved or emptied where the workspace each
//!   output shows would not tell it (see **Workspaces**): a command that may add, rename or empty
//!   one ([`moved_by`]); a window closed on an unnamed workspace that an output lists, other than
//!   the one the last build saw that output show (`State::close`); an output added or removed,
//!   whose workspaces move (`output.rs`). A window's opening adds and drops none: it opens on the
//!   workspace its seat's active output shows, the special one over it or its parent's, and a seat
//!   without an output keeps it on a workspace no output lists, told added once an output brings
//!   it. Yuna sets neither of the layout's options under which an opening would make one: a
//!   workspace a rule names, an empty one kept last;
//! - at each change of the layout (`State::mark_layout_changed`): the focus, and the state of
//!   the windows another window's operation changes, which no change point names (see the
//!   build);
//! - a client that left (`Compositor::free_departed_clients`) or connections refused
//!   (`seats.rs`), each kept as its event at once, in the order they came.
//!
//! A mark repeats cheaply: a map by window, emptied by each build with its capacity kept, so that
//! a round at rest, or one in which clients only draw, marks and allocates nothing.
//!
//! **The build** ([`take`]) turns the marks into events, comparing each fact marked with what it
//! last told, kept for each window, output and seat, the texts cut to [`MAX_EVENT_TEXT`]: a fact
//! changed and changed back tells nothing, one changed a thousand times one event. It reads the
//! windows marked alone, counted in [`EventMarks::windows_described`]. A window's place is built
//! once no arrangement is pending; until then its mark waits. A placed window's workspace is
//! named from its [`Placed::workspace`] (`Layout::workspace_name`, whose cost follows the
//! workspaces); a window marked that no output arranges is named its workspace from its place
//! ([`Layout::window_place`](yuna_layout::Layout::window_place)), at the same cost. A build that
//! places windows reads each output's arrangement once, a lookup per window it holds. A window's
//! state is read from the layout (`Layout::window`), at a cost that grows with its workspace's
//! windows. Its order is `yuna_ipc::Event`'s; [`watch`] marks every window, output and
//! workspace there is then, so that the first build tells them, a window's state included.
//!
//! **Workspaces.** A build compares the workspaces with what it told when one may have changed:
//! when one was marked, or when, after a change of the layout, an output shows another workspace
//! than the one told (`Layout::shown_workspaces`, a lookup per output), as an activation, a click
//! or a command may make it. That comparison also sees the workspaces the layout drops: an unnamed
//! one, once it is empty and its output shows another. One that its output was told to show goes
//! only once that output shows another; any other must first lose its name or its last window,
//! which the marks above see: its name by `RemoveWorkspace`, its last window by a close, or by a
//! move, which takes a window out of the workspace its output shows. The build then reads every
//! output's workspaces as the reads list them (`Layout::workspaces`), counted in
//! [`EventMarks::workspaces_described`], each one's windows' ids copied, counted in
//! [`EventMarks::workspace_window_ids_copied`]; tells each that differs from what was told added or
//! changed, then each told that is listed no more removed. So a build reads no workspace while none
//! changed: a round at rest, a client that draws, a title, a window's size or state, the focus, a
//! window opened, moved within its workspace, or closed on a named workspace or the one its output
//! was told to show, an output configured or moved. When one may have changed, it reads them all,
//! the layout giving no lighter read: its cost follows the workspaces and the windows on outputs,
//! not what changed among them. A change point that came to add, rename, move or empty a workspace
//! otherwise would need its mark here: the oracle, `tests/headless/event_stream.rs`, compares the
//! workspaces after each of its steps.
//!
//! **A state no change point names.** Two changes reach a window through another's operation,
//! so the build after a change of the layout reads them itself:
//!
//! - a fullscreen ends when, in dwindle, another window goes fullscreen into its workspace or
//!   takes its focus, or its workspace switches its tiling: each window told fullscreen is read
//!   again, its workspace shown or not;
//! - a minimised window comes back when it is focused, whoever focuses it (ADR-0183): each window
//!   told minimised that the layout no longer holds minimised (`Layout::is_minimised`, a lookup)
//!   is read again.
//!
//! The first costs a read of each window told fullscreen, every seat's, at each build that
//! follows a change of any seat's layout: a game's one, a few at most in use, but as many as
//! the seats make fullscreen, each read's cost growing with its workspace's windows. A layout
//! that told which windows' state an operation changed would cost what changed alone.
//!
//! **Bounds.** What was told: one entry per open window, at most
//! [`MAX_WINDOWS`](crate::MAX_WINDOWS), with three texts of [`MAX_EVENT_TEXT`] at most, and its id
//! again among those told fullscreen or minimised; one per output, at most
//! [`MAX_OUTPUTS`](crate::MAX_OUTPUTS), with the workspace it shows; one per workspace the outputs
//! hold, as many as the layout holds, which has no bound on them ([debt](../../../docs/debt.md)),
//! each with a name of [`MAX_EVENT_TEXT`] at most; one per seat that focuses a window. The marks:
//! the windows marked since the last build, the open ones and those opened and closed meanwhile,
//! each of the latter with two texts of [`MAX_EVENT_TEXT`]; the clients that left and the refusals
//! since. Each watcher builds at the end of each round, the MCP server and the IPC socket's server
//! alike, and logs what it built in its seats' logs (`ipc/log.rs`), so that these hold what one
//! round brought; a caller that watches and never builds keeps them growing.
//!
//! **Limits.** A window's process id, shell and texts are read when a build first tells it, or at
//! its close: a window whose client left before is told opened without its process id, and an X11
//! window destroyed before it was unmapped, or whose Xwayland ended, without its texts, Yuna's
//! record of it gone. A change of a window's process id after it opened is not told.

use std::collections::hash_map::Entry;

use rustc_hash::{FxHashMap, FxHashSet};
use yuna_ipc::{Command, Event, MAX_EVENT_TEXT, ProtocolError};
use yuna_layout::{Layout, Placed, WorkspaceInfo};
use yuna_types::{OutputId, Rect, SeatId, WindowId, WorkspaceId};

use crate::MAX_CLIENTS_PER_SEAT;
use crate::compositor::OutputDescription;
use crate::shell::{Toplevel, WindowFacts};
use crate::state::State;

/// The marks since the last build and what was told, once someone watches; none before.
#[derive(Debug, Default)]
pub(crate) struct EventMarks(Option<Marks>);

#[derive(Debug, Default)]
struct Marks {
    /// The windows marked since the last build, by id.
    windows: FxHashMap<WindowId, WindowMark>,
    /// The outputs marked since the last build: added, changed or removed, as the build finds.
    outputs: FxHashSet<OutputId>,
    /// Whether the layout changed since the last build: a seat's focus may have moved, a
    /// window's state through another's operation, and the workspace an output shows.
    layout_changed: bool,
    /// Whether a workspace may have been added, renamed, moved or emptied since the last build
    /// where the comparison of the workspaces the outputs show would not see it: a command that
    /// may add, rename or empty one, a window closed that may empty one, an output added or
    /// removed, or watching began.
    workspaces: bool,
    /// The clients that left and the refusals since the last build, in the order they came.
    clients: Vec<Event>,
    told: Told,
    /// How many windows the builds read, since watching began.
    described: u64,
    /// How many workspaces the builds read, since watching began.
    workspaces_described: u64,
    /// How many window ids the builds copied from the workspaces they read, since watching
    /// began.
    workspace_window_ids: u64,
    /// The marked windows' ids, by id, for a build: its capacity kept.
    order: Vec<WindowId>,
    /// Windows' places in their outputs' arrangements, for the arrangement's comparison and a
    /// build: its capacity kept.
    places: FxHashMap<WindowId, Arranged>,
    /// The workspaces a build listed, for those it told that are listed no more: its capacity
    /// kept.
    listed: FxHashSet<WorkspaceId>,
}

/// What may have changed of a window since the last build.
#[derive(Debug, Default)]
struct WindowMark {
    /// It opened, on this seat.
    opened: Option<SeatId>,
    /// Its title or application id.
    texts: bool,
    /// Where it rests: kept while an arrangement is pending.
    place: bool,
    /// Whether it floats, is fullscreen or is minimised.
    state: bool,
    /// Whether it answers pings.
    answers: bool,
    /// It closed.
    closed: bool,
    /// What it was, read at its close when no build had told it opened, its texts cut.
    facts: Option<WindowFacts>,
}

/// What the builds told, the texts cut as they were told.
#[derive(Debug, Default)]
struct Told {
    windows: FxHashMap<WindowId, ToldWindow>,
    outputs: FxHashMap<OutputId, OutputDescription>,
    /// The window each seat focuses, for the seats that focus one.
    focus: FxHashMap<SeatId, WindowId>,
    /// The windows told fullscreen, which another window's operation may take out of it.
    fullscreen: FxHashSet<WindowId>,
    /// The windows told minimised, which whoever focuses one brings back.
    minimised: FxHashSet<WindowId>,
    /// The workspaces told, by id.
    workspaces: FxHashMap<WorkspaceId, ToldWorkspace>,
    /// The workspace each output was told it shows: what a change of the layout is compared
    /// with, for a workspace shown that nothing marked.
    shown: FxHashMap<OutputId, WorkspaceId>,
}

/// A workspace as `WorkspaceAdded` and `WorkspaceChanged` tell it, its name cut.
#[derive(Debug, Clone, PartialEq)]
struct ToldWorkspace {
    seat: SeatId,
    name: Option<String>,
    output: OutputId,
    shown: bool,
}

impl ToldWorkspace {
    /// The event that tells it, workspace `workspace_id`: added, or changed.
    fn event(&self, workspace_id: WorkspaceId, added: bool) -> Event {
        let (seat, name, output, shown) = (self.seat, self.name.clone(), self.output, self.shown);
        if added {
            Event::WorkspaceAdded {
                seat,
                workspace_id,
                name,
                output,
                shown,
            }
        } else {
            Event::WorkspaceChanged {
                seat,
                workspace_id,
                name,
                output,
                shown,
            }
        }
    }
}

/// What the builds told of an open window.
#[derive(Debug)]
struct ToldWindow {
    seat: SeatId,
    title: Option<String>,
    app_id: Option<String>,
    unresponsive: bool,
    /// Where it rests: nowhere until its first `WindowPlaced`.
    placement: Placement,
    /// Tiled, not fullscreen and not minimised until its first `WindowStateChanged`.
    state: WindowState,
}

/// Where a window rests, as `WindowPlaced` tells it.
#[derive(Debug, Default, PartialEq)]
struct Placement {
    output: Option<OutputId>,
    workspace_id: Option<WorkspaceId>,
    workspace: Option<String>,
    place: Option<Rect>,
}

/// Whether a window floats, is fullscreen and is minimised, as `WindowStateChanged` tells it.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct WindowState {
    floating: bool,
    fullscreen: bool,
    minimised: bool,
}

impl WindowState {
    /// `window`'s state in the layout now; none for a window it does not hold.
    fn of(state: &State, window: WindowId) -> Option<WindowState> {
        state.layout.window(window).map(|info| WindowState {
            floating: info.floating,
            fullscreen: info.fullscreen,
            minimised: info.minimised,
        })
    }
}

/// A window's place in an output's arrangement.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arranged {
    output: OutputId,
    rect: Rect,
    workspace: WorkspaceId,
}

impl Arranged {
    fn of(output: OutputId, placed: &Placed) -> Arranged {
        Arranged {
            output,
            rect: placed.rect,
            workspace: placed.workspace,
        }
    }
}

/// `text`'s first [`MAX_EVENT_TEXT`] bytes at most, cut at a character's boundary: a text as an
/// event and a description give it, and what a text read elsewhere is cut to before it is
/// compared with one of theirs.
pub(crate) fn cut(text: &str) -> &str {
    let mut end = text.len().min(MAX_EVENT_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` as an event gives it, [`cut`].
fn bounded(text: Option<&str>) -> Option<String> {
    text.map(|text| cut(text).to_owned())
}

/// `text`, [`cut`] where it lies, without a copy: a title, an application id or a workspace's
/// name as `Compositor::windows` describes it, so that a description gives the text its events
/// give.
pub(crate) fn cut_in_place(mut text: String) -> String {
    let end = cut(&text).len();
    text.truncate(end);
    text
}

impl EventMarks {
    /// Whether someone watches: what a change point whose mark costs more than a test asks
    /// first.
    pub(crate) fn watching(&self) -> bool {
        self.0.is_some()
    }

    /// The mark of `window`, made empty if it has none; none while nobody watches.
    fn window(&mut self, window: WindowId) -> Option<&mut WindowMark> {
        self.0
            .as_mut()
            .map(|marks| marks.windows.entry(window).or_default())
    }

    /// `window` opened on `seat`. No workspace was made or dropped for it (see the module's
    /// documentation).
    pub(crate) fn window_opened(&mut self, window: WindowId, seat: SeatId) {
        if let Some(mark) = self.window(window) {
            mark.opened = Some(seat);
        }
    }

    /// `window`'s title or application id may have changed.
    pub(crate) fn window_texts_changed(&mut self, window: WindowId) {
        if let Some(mark) = self.window(window) {
            mark.texts = true;
        }
    }

    /// Where `window` rests may have changed: its output, its workspace or its place.
    pub(crate) fn window_moved(&mut self, window: WindowId) {
        if let Some(mark) = self.window(window) {
            mark.place = true;
        }
    }

    /// Whether `window` floats, is fullscreen or is minimised may have changed.
    pub(crate) fn window_state_changed(&mut self, window: WindowId) {
        if let Some(mark) = self.window(window) {
            mark.state = true;
        }
    }

    /// Whether `window` answers pings may have changed.
    pub(crate) fn window_answers_changed(&mut self, window: WindowId) {
        if let Some(mark) = self.window(window) {
            mark.answers = true;
        }
    }

    /// Whether `window` opened since the last build, which has not told it: what its close
    /// reads, so that the build tells it opened then closed.
    pub(crate) fn awaits_opening(&self, window: WindowId) -> bool {
        self.0.as_ref().is_some_and(|marks| {
            marks
                .windows
                .get(&window)
                .is_some_and(|mark| mark.opened.is_some())
        })
    }

    /// `window` closes; `facts`, what it was, when no build told it opened
    /// ([`EventMarks::awaits_opening`]). Called before `layout` closes it, so that its workspace
    /// is read where it is: marks the workspaces when that workspace may be left empty and go
    /// unseen ([`Marks::close_may_drop_unseen`]).
    pub(crate) fn window_closed(
        &mut self,
        window: WindowId,
        facts: Option<WindowFacts>,
        layout: &Layout,
    ) {
        if let Some(marks) = &mut self.0 {
            let mark = marks.windows.entry(window).or_default();
            mark.closed = true;
            mark.facts = facts.map(|facts| WindowFacts {
                app_id: bounded(facts.app_id.as_deref()),
                title: bounded(facts.title.as_deref()),
                ..facts
            });
            if !marks.workspaces && marks.close_may_drop_unseen(layout, window) {
                marks.workspaces = true;
            }
        }
    }

    /// `output` was configured or moved: its workspaces stay as they are.
    pub(crate) fn output_changed(&mut self, output: OutputId) {
        if let Some(marks) = &mut self.0 {
            marks.outputs.insert(output);
        }
    }

    /// `output` was added or removed: its workspaces, or those it takes, may have moved, and a
    /// workspace been made for it.
    pub(crate) fn output_added_or_removed(&mut self, output: OutputId) {
        if let Some(marks) = &mut self.0 {
            marks.outputs.insert(output);
            marks.workspaces = true;
        }
    }

    /// A workspace may have been added, renamed or emptied, which the next build reads
    /// ([`take`]).
    fn workspaces_may_have_changed(&mut self) {
        if let Some(marks) = &mut self.0 {
            marks.workspaces = true;
        }
    }

    /// The layout changed: a seat's focus may have moved, and a window's state through another
    /// window's operation, which the next build reads ([`take`]).
    pub(crate) fn focus_may_have_moved(&mut self) {
        if let Some(marks) = &mut self.0 {
            marks.layout_changed = true;
        }
    }

    /// `output` was arranged again, from `before` to `after`: marks each window whose rectangle
    /// or workspace changed, or that came into or left its arrangement. In the same order, as an
    /// arrangement that moved nothing gives, it compares pairwise; else through a map by window,
    /// its capacity kept.
    pub(crate) fn arranged(&mut self, output: OutputId, before: &[Placed], after: &[Placed]) {
        let Some(marks) = &mut self.0 else {
            return;
        };
        let same_windows = before.len() == after.len()
            && before
                .iter()
                .zip(after)
                .all(|(old, new)| old.window == new.window);
        if same_windows {
            for (old, new) in before.iter().zip(after) {
                if Arranged::of(output, old) != Arranged::of(output, new) {
                    marks.windows.entry(new.window).or_default().place = true;
                }
            }
            return;
        }
        marks.places.clear();
        marks.places.extend(
            before
                .iter()
                .map(|placed| (placed.window, Arranged::of(output, placed))),
        );
        for placed in after {
            if marks.places.remove(&placed.window) != Some(Arranged::of(output, placed)) {
                marks.windows.entry(placed.window).or_default().place = true;
            }
        }
        for &left in marks.places.keys() {
            marks.windows.entry(left).or_default().place = true;
        }
        marks.places.clear();
    }

    /// A client of `seat`, its number `client`, process `pid`, left, ended for `error` or not.
    pub(crate) fn client_left(
        &mut self,
        seat: SeatId,
        client: u64,
        pid: Option<i32>,
        error: Option<ProtocolError>,
    ) {
        if let Some(marks) = &mut self.0 {
            marks.clients.push(Event::ClientLeft {
                seat,
                client,
                pid,
                error,
            });
        }
    }

    /// `seat`'s socket refused `refused` connections since it last told some.
    pub(crate) fn client_refused(&mut self, seat: SeatId, refused: u64) {
        if let Some(marks) = &mut self.0 {
            marks.clients.push(Event::ClientRefused {
                seat,
                bound: MAX_CLIENTS_PER_SEAT,
                refused,
            });
        }
    }

    /// How many windows the builds read since watching began, each window counted once a build
    /// that read it: what the tests check a build's cost by.
    pub(crate) fn windows_described(&self) -> u64 {
        self.0.as_ref().map_or(0, |marks| marks.described)
    }

    /// How many workspaces the builds read since watching began, each counted once a build that
    /// read it: what the tests check a build's cost by.
    pub(crate) fn workspaces_described(&self) -> u64 {
        self.0
            .as_ref()
            .map_or(0, |marks| marks.workspaces_described)
    }

    /// How many window ids the builds copied from the workspaces they read since watching
    /// began: what the tests check a build's cost by, beside the workspaces.
    pub(crate) fn workspace_window_ids_copied(&self) -> u64 {
        self.0
            .as_ref()
            .map_or(0, |marks| marks.workspace_window_ids)
    }
}

/// From now on, marks what events tell, and marks every window, output and workspace there is
/// now, and the focus, so that the first build tells them. Watching again changes nothing.
pub(crate) fn watch(state: &mut State) {
    if state.events.0.is_some() {
        return;
    }
    let mut marks = Marks {
        layout_changed: true,
        workspaces: true,
        ..Marks::default()
    };
    for &window in state.windows.keys() {
        if let Some(seat) = state.layout.seat_of_window(window) {
            marks.windows.entry(window).or_default().opened = Some(seat);
        }
    }
    marks
        .outputs
        .extend(state.outputs.iter().map(|output| output.id));
    state.events.0 = Some(marks);
}

/// What `command` may change that no arrangement sees, read before it runs: marks the
/// workspaces when it may add, rename or empty one ([`may_add_rename_or_empty_a_workspace`]);
/// marks the state of the window it floats, tiles or makes fullscreen, the one named or the one
/// the seat focuses, a window hidden included; and gives the windows whose workspace it may
/// change, for the caller to mark moved once the command changed the layout, which no
/// arrangement sees when they are hidden before and after: the window a move names or the seat
/// focuses, and the windows of a workspace that loses its name. Nothing while nobody watches, so
/// that a command reads nothing for the events then.
pub(crate) fn moved_by(state: &mut State, seat: SeatId, command: &Command) -> Vec<WindowId> {
    if !state.events.watching() {
        return Vec::new();
    }
    if may_add_rename_or_empty_a_workspace(command) {
        state.events.workspaces_may_have_changed();
    }
    match command {
        Command::SetFloating { window, .. } | Command::SetFullscreen { window, .. } => {
            if let Some(window) = window.or_else(|| state.layout.focused(seat)) {
                state.events.window_state_changed(window);
            }
            Vec::new()
        }
        Command::MoveWindowToWorkspace { window, .. }
        | Command::MoveWindowToSpecial { window, .. }
        | Command::MoveWindowToOutput { window, .. } => window
            .or_else(|| state.layout.focused(seat))
            .into_iter()
            .collect(),
        Command::MoveFocused(_) => state.layout.focused(seat).into_iter().collect(),
        Command::RemoveWorkspace(name) => state.layout.named_workspace_windows(seat, name),
        _ => Vec::new(),
    }
}

/// Whether `command` may add, rename or empty a workspace, which the build would not see by the
/// workspaces the outputs show alone: a name new to the seat makes one (`AddWorkspace`,
/// `FocusWorkspace`, `MoveWindowToWorkspace`); `RemoveWorkspace` takes one's name; a move takes a
/// window out of the workspace its output shows, which may be left empty, and go once hidden,
/// that output showing again the one the last build told (`MoveWindowToWorkspace`,
/// `MoveWindowToSpecial`, `MoveWindowToOutput`). The rest change at most which workspace an
/// output shows, which the build compares, and what lies within one workspace.
fn may_add_rename_or_empty_a_workspace(command: &Command) -> bool {
    matches!(
        command,
        Command::AddWorkspace { .. }
            | Command::RemoveWorkspace(_)
            | Command::FocusWorkspace(_)
            | Command::MoveWindowToWorkspace { .. }
            | Command::MoveWindowToSpecial { .. }
            | Command::MoveWindowToOutput { .. }
    )
}

/// The events since the last build, in `yuna_ipc::Event`'s order; none while nobody watches.
pub(crate) fn take(state: &mut State) -> Vec<Event> {
    let Some(mut marks) = state.events.0.take() else {
        return Vec::new();
    };
    let mut events = Vec::new();
    marks.build_outputs(state, &mut events);
    let layout_changed = std::mem::take(&mut marks.layout_changed);
    marks.build_workspaces(state, layout_changed, &mut events);
    if layout_changed {
        marks.mark_states_others_change(state);
    }
    marks.build_windows(state, &mut events);
    if layout_changed {
        marks.build_focus(state, &mut events);
    }
    events.append(&mut marks.clients);
    state.events.0 = Some(marks);
    events
}

impl Marks {
    /// The outputs marked: added and changed in the order they were created, then removed, by
    /// id.
    fn build_outputs(&mut self, state: &State, events: &mut Vec<Event>) {
        if self.outputs.is_empty() {
            return;
        }
        for output in &state.outputs {
            if !self.outputs.contains(&output.id) {
                continue;
            }
            let now = output.description();
            let (seat, id) = (now.seat, now.id);
            let event = match self.told.outputs.get(&id) {
                None => Event::OutputAdded { seat, output: id },
                Some(told) if *told != now => Event::OutputChanged { seat, output: id },
                Some(_) => continue,
            };
            events.push(event);
            self.told.outputs.insert(id, now);
        }
        let mut removed: Vec<OutputId> = self
            .outputs
            .iter()
            .copied()
            .filter(|&id| state.output_index(id).is_none())
            .collect();
        removed.sort_unstable();
        for output in removed {
            if let Some(told) = self.told.outputs.remove(&output) {
                events.push(Event::OutputRemoved {
                    seat: told.seat,
                    output,
                });
            }
        }
        self.outputs.clear();
    }

    /// The workspaces, when one may have changed, or, the layout having changed, an output shows
    /// another than the one told: added and changed output by output, in the order the outputs
    /// were created, each output's in the order the layout lists them; then those told that are
    /// listed no more, removed, by id.
    fn build_workspaces(&mut self, state: &State, layout_changed: bool, events: &mut Vec<Event>) {
        let marked = std::mem::take(&mut self.workspaces);
        if !marked && !(layout_changed && self.shown_moved(state)) {
            return;
        }
        self.listed.clear();
        self.told.shown.clear();
        for output in &state.outputs {
            let Ok(workspaces) = state.layout.workspaces(output.id) else {
                continue;
            };
            for WorkspaceInfo {
                id,
                name,
                shown,
                windows,
                ..
            } in workspaces
            {
                self.workspaces_described += 1;
                self.workspace_window_ids += windows.len() as u64;
                self.listed.insert(id);
                if shown {
                    self.told.shown.insert(output.id, id);
                }
                let now = ToldWorkspace {
                    seat: output.seat,
                    name: name.map(cut_in_place),
                    output: output.id,
                    shown,
                };
                let added = match self.told.workspaces.get(&id) {
                    None => true,
                    Some(told) if *told != now => false,
                    Some(_) => continue,
                };
                events.push(now.event(id, added));
                self.told.workspaces.insert(id, now);
            }
        }
        let mut removed: Vec<(WorkspaceId, SeatId)> = self
            .told
            .workspaces
            .iter()
            .filter(|(id, _)| !self.listed.contains(id))
            .map(|(&id, told)| (id, told.seat))
            .collect();
        removed.sort_unstable();
        for (workspace_id, seat) in removed {
            self.told.workspaces.remove(&workspace_id);
            events.push(Event::WorkspaceRemoved { seat, workspace_id });
        }
    }

    /// Whether closing `window`, which the layout still holds, may leave its workspace empty and
    /// have it go unseen by a build that compares the workspaces the outputs show alone: an
    /// unnamed workspace an output lists, other than the one the last build saw that output show.
    /// That one goes only once its output shows another, which the build sees; a named one, a
    /// special one and one without an output, which the reads do not list, never go unseen. A
    /// workspace no build told counts as unnamed, though one added since marked the workspaces
    /// already. A lookup of the window's workspace among its seat's.
    fn close_may_drop_unseen(&self, layout: &Layout, window: WindowId) -> bool {
        let Some(place) = layout.window_place(window) else {
            return false;
        };
        let Some(output) = place.output.filter(|_| !place.special) else {
            return false;
        };
        let shown_when_told = self.told.shown.get(&output) == Some(&place.workspace);
        let named = self
            .told
            .workspaces
            .get(&place.workspace)
            .is_some_and(|told| told.name.is_some());
        !shown_when_told && !named
    }

    /// Whether an output shows another workspace than the one told, or is one no build told of:
    /// a lookup per output.
    fn shown_moved(&self, state: &State) -> bool {
        state.outputs.iter().any(|output| {
            let shown = state
                .layout
                .shown_workspaces(output.id)
                .ok()
                .map(|shown| shown.main.id);
            shown != self.told.shown.get(&output.id).copied()
        })
    }

    /// Marks the state of the windows whose state another window's operation may have changed,
    /// the layout having changed: each window told fullscreen, and each told minimised that the
    /// layout no longer holds minimised.
    fn mark_states_others_change(&mut self, state: &State) {
        let back = self
            .told
            .minimised
            .iter()
            .filter(|&&window| !state.layout.is_minimised(window));
        for &window in self.told.fullscreen.iter().chain(back) {
            self.windows.entry(window).or_default().state = true;
        }
    }

    /// The windows marked, by id: opened, changed, placed, state changed, unresponsive or
    /// responsive, and closed for one opened since the last build; then the windows closed that
    /// an earlier build told, by id. A place waits while an arrangement is pending, its mark
    /// kept; a state is built at once, as the layout holds it.
    fn build_windows(&mut self, state: &State, events: &mut Vec<Event>) {
        if self.windows.is_empty() {
            return;
        }
        let arranged = !state.layout_dirty;
        self.order.clear();
        self.order.extend(self.windows.keys().copied());
        self.order.sort_unstable();
        // A window new to the readers has its place built too.
        let places_needed = arranged
            && self.windows.iter().any(|(window, mark)| {
                !mark.closed && (mark.place || !self.told.windows.contains_key(window))
            });
        if places_needed {
            self.read_places(state);
        }
        let mut closed = Vec::new();
        for index in 0..self.order.len() {
            let window = self.order[index];
            let Some(mark) = self.windows.remove(&window) else {
                continue;
            };
            if mark.closed {
                self.build_closed(window, mark, &mut closed, events);
                continue;
            }
            let toplevel = state
                .windows
                .get(&window)
                .and_then(|surface| state.toplevels.get(surface));
            let Some(toplevel) = toplevel else {
                continue;
            };
            if self.build_open(state, window, toplevel, mark, arranged, events) {
                self.windows.entry(window).or_default().place = true;
            }
        }
        for (seat, window) in closed {
            events.push(Event::WindowClosed { seat, window });
        }
        self.places.clear();
    }

    /// Each window marked that an output arranges, with its place there.
    fn read_places(&mut self, state: &State) {
        self.places.clear();
        for output in &state.outputs {
            for placed in &output.placed {
                if self.windows.contains_key(&placed.window) {
                    self.places
                        .insert(placed.window, Arranged::of(output.id, placed));
                }
            }
        }
    }

    /// A window marked closed: told closed after the windows when a build told it opened, else
    /// opened and closed now, from what its close read.
    fn build_closed(
        &mut self,
        window: WindowId,
        mark: WindowMark,
        closed: &mut Vec<(SeatId, WindowId)>,
        events: &mut Vec<Event>,
    ) {
        if let Some(told) = self.told.windows.remove(&window) {
            self.told.fullscreen.remove(&window);
            self.told.minimised.remove(&window);
            closed.push((told.seat, window));
            return;
        }
        let (Some(seat), Some(facts)) = (mark.opened, mark.facts) else {
            return;
        };
        events.push(Event::WindowOpened {
            seat,
            window,
            app_id: facts.app_id,
            title: facts.title,
            pid: facts.pid,
            shell: facts.shell,
        });
        events.push(Event::WindowClosed { seat, window });
    }

    /// An open window marked: opened, changed, placed, state changed and unresponsive or
    /// responsive, each told when it differs from what was told. Returns whether its place waits
    /// for the arrangement pending.
    fn build_open(
        &mut self,
        state: &State,
        window: WindowId,
        toplevel: &Toplevel,
        mut mark: WindowMark,
        arranged: bool,
        events: &mut Vec<Event>,
    ) -> bool {
        self.described += 1;
        let told = match self.told.windows.entry(window) {
            Entry::Occupied(told) => told.into_mut(),
            Entry::Vacant(vacant) => {
                let Some(seat) = mark.opened.or_else(|| state.layout.seat_of_window(window)) else {
                    return false;
                };
                let facts = state.window_facts(toplevel);
                let (title, app_id) = (
                    bounded(facts.title.as_deref()),
                    bounded(facts.app_id.as_deref()),
                );
                events.push(Event::WindowOpened {
                    seat,
                    window,
                    app_id: app_id.clone(),
                    title: title.clone(),
                    pid: facts.pid,
                    shell: facts.shell,
                });
                // Every fact of a window new to the readers is built: its texts were just told.
                mark.texts = false;
                mark.place = true;
                mark.state = true;
                mark.answers = true;
                vacant.insert(ToldWindow {
                    seat,
                    title,
                    app_id,
                    unresponsive: false,
                    placement: Placement::default(),
                    state: WindowState::default(),
                })
            }
        };
        let seat = told.seat;
        if mark.texts {
            let facts = state.window_facts(toplevel);
            // Compared as told, cut, without a copy.
            let same = |told: &Option<String>, now: &Option<String>| {
                told.as_deref() == now.as_deref().map(cut)
            };
            if !same(&told.title, &facts.title) || !same(&told.app_id, &facts.app_id) {
                told.title = bounded(facts.title.as_deref());
                told.app_id = bounded(facts.app_id.as_deref());
                events.push(Event::WindowChanged {
                    seat,
                    window,
                    title: told.title.clone(),
                    app_id: told.app_id.clone(),
                });
            }
        }
        let waits = mark.place && !arranged;
        if mark.place && arranged {
            let placement = placement(state, window, toplevel, self.places.get(&window));
            if placement != told.placement {
                events.push(Event::WindowPlaced {
                    seat,
                    window,
                    output: placement.output,
                    workspace_id: placement.workspace_id,
                    workspace: placement.workspace.clone(),
                    place: placement.place,
                });
                told.placement = placement;
            }
        }
        if mark.state
            && let Some(now) = WindowState::of(state, window)
            && now != told.state
        {
            events.push(Event::WindowStateChanged {
                seat,
                window,
                floating: now.floating,
                fullscreen: now.fullscreen,
                minimised: now.minimised,
            });
            told.state = now;
            keep_if(&mut self.told.fullscreen, window, now.fullscreen);
            keep_if(&mut self.told.minimised, window, now.minimised);
        }
        if mark.answers {
            let unresponsive = toplevel
                .x11()
                .is_some_and(|x11| state.x11_unresponsive(x11));
            if unresponsive != told.unresponsive {
                events.push(if unresponsive {
                    Event::WindowUnresponsive { seat, window }
                } else {
                    Event::WindowResponsive { seat, window }
                });
                told.unresponsive = unresponsive;
            }
        }
        waits
    }

    /// Each seat's focus, by seat, told where it moved since the last build: a seat's or a
    /// seat's gone. A window the layout holds that Yuna does not show, a test seam's, is no
    /// focus to tell.
    fn build_focus(&mut self, state: &State, events: &mut Vec<Event>) {
        let mut seats = state.seat_ids();
        seats.extend(self.told.focus.keys().copied());
        seats.sort_unstable();
        seats.dedup();
        for seat in seats {
            let now = state
                .layout
                .focused(seat)
                .filter(|window| state.windows.contains_key(window));
            if now == self.told.focus.get(&seat).copied() {
                continue;
            }
            events.push(Event::Focus { seat, window: now });
            match now {
                Some(window) => self.told.focus.insert(seat, window),
                None => self.told.focus.remove(&seat),
            };
        }
    }
}

/// `window` in `set` when `holds`, out of it otherwise.
fn keep_if(set: &mut FxHashSet<WindowId>, window: WindowId, holds: bool) {
    if holds {
        set.insert(window);
    } else {
        set.remove(&window);
    }
}

/// Where `window`, of `toplevel`, rests now, as its description gives it: the output that shows
/// it, its place in that output's arrangement, and its workspace, by id and by name, from
/// `arranged`, its place in an output's arrangement, when it has one, else from its place in the
/// layout.
fn placement(
    state: &State,
    window: WindowId,
    toplevel: &Toplevel,
    arranged: Option<&Arranged>,
) -> Placement {
    let output = toplevel.shown_on;
    let place = arranged
        .filter(|arranged| Some(arranged.output) == output)
        .map(|arranged| arranged.rect);
    let workspace_id = match arranged {
        Some(arranged) => Some(arranged.workspace),
        None => state
            .layout
            .window_place(window)
            .map(|place| place.workspace),
    };
    let workspace = workspace_id.and_then(|id| bounded(state.layout.workspace_name(id)));
    Placement {
        output,
        workspace_id,
        workspace,
        place,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_at_a_characters_boundary() {
        // 900 bytes of a character of 3: 512 falls inside the 171st.
        let long = "€".repeat(300);
        assert_eq!(cut(&long).len(), 510);
        assert!(long.starts_with(cut(&long)));
        assert_eq!(cut("short"), "short");
        assert_eq!(cut(""), "");
        let exact = "a".repeat(MAX_EVENT_TEXT + 1);
        assert_eq!(cut(&exact).len(), MAX_EVENT_TEXT);
        assert_eq!(cut_in_place(long.clone()), cut(&long));
        assert_eq!(cut_in_place("short".to_owned()), "short");
        // Characters of 4 bytes: 512 falls on a boundary, or 3 bytes into one.
        let wide = "\u{1F600}".repeat(200);
        assert_eq!(cut(&wide).len(), 512);
        let shifted = format!("a{wide}");
        assert_eq!(cut(&shifted).len(), 509);
        assert!(shifted.starts_with(cut(&shifted)));
    }

    #[test]
    fn nothing_is_marked_or_built_unwatched() {
        let mut marks = EventMarks::default();
        marks.window_opened(WindowId(1), SeatId(2));
        marks.window_texts_changed(WindowId(1));
        marks.window_state_changed(WindowId(1));
        marks.output_changed(OutputId(1));
        marks.output_added_or_removed(OutputId(2));
        marks.focus_may_have_moved();
        marks.client_refused(SeatId(2), 1);
        assert!(marks.0.is_none());
        assert!(!marks.awaits_opening(WindowId(1)));
        assert_eq!(marks.windows_described(), 0);
        assert_eq!(marks.workspaces_described(), 0);
        assert_eq!(marks.workspace_window_ids_copied(), 0);
    }
}
