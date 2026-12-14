//! Yuna's commands and events: what a caller may ask of the compositor, why the compositor
//! refuses one
//! ([ADR-0146](../../../docs/adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md)),
//! and what it tells has happened
//! ([ADR-0153](../../../docs/adr/0153-one-event-stream-marks-at-the-change-mcps-log-per-seat-the-bound.md)).
//!
//! One command type serves every caller: the tests, MCP and the IPC socket today, key bindings,
//! gestures, the configuration's actions and Hollow later
//! ([ADR-0082](../../../docs/adr/0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md),
//! item 14). A [`Command`] is relative to its [`Caller`]: it acts on the caller's seat, and a
//! command on a window with no window named acts on the window the caller's seat focuses, as a key
//! binding does. The compositor answers with [`Done`] when it applies a command, and with a
//! [`Refusal`] when it does not; a refused command changes nothing.
//!
//! One event stream serves every reader in the same way (ADR-0082, item 14): an [`Event`] says
//! what happened on a seat, a window opened or placed, the focus moved, a client left; its
//! documentation gives when the compositor builds them, and their order. MCP's `events` tool and
//! the IPC socket's subscriptions tell them today, Hollow later.
//!
//! # What it promises
//!
//! - Data only: no behaviour beyond naming what a command targets ([`Command::window`],
//!   [`Command::output`]) and the seat of an event ([`Event::seat`]), no wire format. Hollow's
//!   protocol is decided with Hollow's interface (Stage 2c).
//! - A contract in 0.x
//!   ([ADR-0079](../../../docs/adr/0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)):
//!   once Hollow uses it, each change is announced in the changelog; what MCP's `events` and
//!   `workspaces` tell of it is MCP's contract, whose changes are announced already. Its
//!   enums are `#[non_exhaustive]`, so that a command, a reason or a kind of event added is not a
//!   break for the programs that match on them.
//! - Level 1 of the crate map, on `yuna-types` alone
//!   ([ADR-0151](../../../docs/adr/0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)).
//!
//! A command added states, in [`Command::window`] and [`Command::output`], the window and the
//! output it names, which the compositor checks are its caller's seat's before running it; the
//! compiler asks for it, since both list every variant.

#![forbid(unsafe_code)]

mod event;

use std::fmt;

use yuna_types::{Direction, OutputId, SeatId, Tiling, WindowId};

pub use event::{Event, MAX_EVENT_TEXT, ProtocolError};

/// Who asks a command, which decides what it may reach: its seat now; the lock's permission and
/// Hollow's role when they come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Caller {
    /// The seat the caller acts for: its commands reach that seat's outputs, workspaces and
    /// windows alone.
    pub seat: SeatId,
}

impl Caller {
    /// A caller acting for `seat`: a test, an agent through MCP, or the seat's own bindings.
    pub fn on_seat(seat: SeatId) -> Caller {
        Caller { seat }
    }
}

/// What a caller may ask. Workspaces are named by their names on the caller's seat. A window
/// given as `None` is the window the caller's seat focuses. Not `Eq`: an output's values hold
/// rates and scales ([`OutputSettings`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Command {
    /// Focuses a window, showing its workspace on its output; a minimised window comes back to
    /// its place first (ADR-0168).
    FocusWindow(WindowId),
    /// Moves the focus to the next window on screen in a direction, or to the next output.
    Focus(Direction),
    /// Focuses an output: the window it shows focused, if any.
    FocusOutput(OutputId),
    /// Shows a workspace and focuses it.
    FocusWorkspace(String),
    /// Shows the workspace above (`Up`) or below (`Down`) the one shown, on the focused output.
    FocusWorkspaceRelative(Direction),
    /// Moves the focused window, or its column, one place in a direction.
    MoveFocused(Direction),
    /// Creates an empty named workspace, on `output` or the focused output.
    AddWorkspace {
        /// Its name, unique on the caller's seat.
        name: String,
        /// The output it goes to; the focused one when none.
        output: Option<OutputId>,
    },
    /// Removes a named workspace: it loses its name and keeps its windows, unnamed; the layout
    /// drops it once it is empty and not shown.
    RemoveWorkspace(String),
    /// Moves a window to a workspace; a window named is focused first, as the move follows the
    /// focus, which brings a minimised one back first.
    MoveWindowToWorkspace {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// The workspace's name.
        workspace: String,
    },
    /// Shows a special workspace over the focused output's, or hides it.
    ToggleSpecial(String),
    /// Moves a window to a special workspace; a window named is focused first, which brings a
    /// minimised one back first.
    MoveWindowToSpecial {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// The special workspace's name.
        special: String,
    },
    /// Moves a window to the workspace an output shows, as [`Command::MoveWindowToWorkspace`]
    /// moves one: a window named is focused first, which brings a minimised one back first, and
    /// the seat follows it there. A window on that output already stays where it is (ADR-0183).
    MoveWindowToOutput {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// The output, one of the caller's seat.
        output: OutputId,
    },
    /// Sets how the focused workspace tiles its windows.
    SetTiling(Tiling),
    /// Makes a window's column as wide as its output, or not.
    SetFullWidth {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// Full width when true.
        on: bool,
    },
    /// Makes a window fullscreen on its output, or not.
    SetFullscreen {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// Fullscreen when true.
        on: bool,
    },
    /// Makes a window float over its workspace, or tiles it again.
    SetFloating {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// Floating when true.
        on: bool,
    },
    /// Asks a floating window's client for a size, once, in one configure, sent even when the
    /// window has that size already: its top-left corner kept, larger than its output allowed,
    /// up to the layout's bound (100,000 on a side), within the minimum and maximum its client
    /// set. The window follows its client's commits after, as a floating window that chooses its
    /// own size does, freed for good from a size a rule or an earlier resize held it at
    /// (ADR-0169, ADR-0183).
    SetFloatingSize {
        /// The window; the focused one when none.
        window: Option<WindowId>,
        /// Its width, in logical units: 1 at least.
        width: u32,
        /// Its height, in logical units: 1 at least.
        height: u32,
    },
    /// Asks a window's client to close it; the window stays until the client does.
    CloseWindow(Option<WindowId>),
    /// Minimises a window, as its client would ask: it leaves the layout and gets nothing, frame
    /// callbacks included, until [`Command::FocusWindow`] brings it back to its place
    /// (ADR-0168). A window minimised already stays so.
    Minimise(Option<WindowId>),
    /// Adds a virtual output to the caller's seat, to the right of every output, with the values
    /// `settings` gives and the default output's for the others; answered with its id
    /// ([`Done::OutputAdded`]). Only virtual outputs come and go (ADR-0183).
    AddOutput(OutputSettings),
    /// Removes an output of the caller's seat: its workspaces, and their windows, go to another
    /// of its outputs. Refused for the seat's last output, which a seat keeps while it lives.
    RemoveOutput(OutputId),
    /// Gives an output of the caller's seat the values `settings` gives, keeping its own for the
    /// others, as a monitor set to another mode: applied whole or refused with nothing changed.
    /// It keeps its top-left corner, and its seat's outputs on its right move with its right
    /// edge.
    ConfigureOutput {
        /// The output, one of the caller's seat.
        output: OutputId,
        /// Its new values.
        settings: OutputSettings,
    },
}

/// The values of an output that [`Command::AddOutput`] adds or [`Command::ConfigureOutput`]
/// changes, each optional: one left out is the default output's for an output added, the
/// output's own for one configured. The compositor checks them; a value out of its range is
/// refused ([`Refusal::InvalidOutputValue`]). `#[non_exhaustive]`, so that a value added is not a
/// break: a caller starts from [`OutputSettings::default`], which gives none, and sets those it
/// wants.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct OutputSettings {
    /// Its width, in physical pixels.
    pub width: Option<u32>,
    /// Its height, in physical pixels.
    pub height: Option<u32>,
    /// Its refresh rate, in Hz.
    pub rate: Option<f64>,
    /// Its scale: physical pixels per logical unit, taken at its nearest 120th, which the output
    /// then reports ([ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)).
    pub scale: Option<f64>,
    /// The least rate of its variable refresh rate's range, in Hz: it runs under VRR from this
    /// rate up to its own. Left out, an output added runs under the default output's range when
    /// no rate is given either, at a fixed rate otherwise; an output configured keeps its own
    /// range, through a change of its rate too. `0` configures an output to a fixed rate; an
    /// output added refuses it.
    pub vrr_min: Option<f64>,
    /// Whether it announces HDR colours, those of the one monitor Yuna knows; SDR colours when
    /// false.
    pub hdr: Option<bool>,
}

impl Command {
    /// The window the command names, if it names one: what the compositor checks is the
    /// caller's seat's before it runs the command (ADR-0146). A command on the focused window
    /// names none. The match lists every variant, so that a new one states its window here.
    pub fn window(&self) -> Option<WindowId> {
        match *self {
            Command::FocusWindow(window) => Some(window),
            Command::MoveWindowToWorkspace { window, .. }
            | Command::MoveWindowToSpecial { window, .. }
            | Command::MoveWindowToOutput { window, .. }
            | Command::SetFullWidth { window, .. }
            | Command::SetFullscreen { window, .. }
            | Command::SetFloating { window, .. }
            | Command::SetFloatingSize { window, .. }
            | Command::CloseWindow(window)
            | Command::Minimise(window) => window,
            Command::Focus(_)
            | Command::FocusOutput(_)
            | Command::FocusWorkspace(_)
            | Command::FocusWorkspaceRelative(_)
            | Command::MoveFocused(_)
            | Command::AddWorkspace { .. }
            | Command::RemoveWorkspace(_)
            | Command::ToggleSpecial(_)
            | Command::SetTiling(_)
            | Command::AddOutput(_)
            | Command::RemoveOutput(_)
            | Command::ConfigureOutput { .. } => None,
        }
    }

    /// The output the command names, if it names one, checked as [`Command::window`] is. The
    /// match lists every variant, so that a new one states its output here.
    pub fn output(&self) -> Option<OutputId> {
        match *self {
            Command::FocusOutput(output)
            | Command::MoveWindowToOutput { output, .. }
            | Command::RemoveOutput(output)
            | Command::ConfigureOutput { output, .. } => Some(output),
            Command::AddWorkspace { output, .. } => output,
            Command::FocusWindow(_)
            | Command::Focus(_)
            | Command::FocusWorkspace(_)
            | Command::FocusWorkspaceRelative(_)
            | Command::MoveFocused(_)
            | Command::RemoveWorkspace(_)
            | Command::MoveWindowToWorkspace { .. }
            | Command::ToggleSpecial(_)
            | Command::MoveWindowToSpecial { .. }
            | Command::SetTiling(_)
            | Command::SetFullWidth { .. }
            | Command::SetFullscreen { .. }
            | Command::SetFloating { .. }
            | Command::SetFloatingSize { .. }
            | Command::CloseWindow(_)
            | Command::Minimise(_)
            | Command::AddOutput(_) => None,
        }
    }

    /// The name of the workspace the command names, if it names one, a special one included:
    /// what the compositor bounds on an agent's seat (ADR-0183). The match lists every variant,
    /// so that a new one states its workspace here.
    pub fn workspace(&self) -> Option<&str> {
        match self {
            Command::FocusWorkspace(name)
            | Command::AddWorkspace { name, .. }
            | Command::RemoveWorkspace(name)
            | Command::MoveWindowToWorkspace {
                workspace: name, ..
            }
            | Command::ToggleSpecial(name)
            | Command::MoveWindowToSpecial { special: name, .. } => Some(name),
            Command::FocusWindow(_)
            | Command::Focus(_)
            | Command::FocusOutput(_)
            | Command::FocusWorkspaceRelative(_)
            | Command::MoveFocused(_)
            | Command::MoveWindowToOutput { .. }
            | Command::SetTiling(_)
            | Command::SetFullWidth { .. }
            | Command::SetFullscreen { .. }
            | Command::SetFloating { .. }
            | Command::SetFloatingSize { .. }
            | Command::CloseWindow(_)
            | Command::Minimise(_)
            | Command::AddOutput(_)
            | Command::RemoveOutput(_)
            | Command::ConfigureOutput { .. } => None,
        }
    }
}

/// What the compositor answers for a command it applied: [`Done::Applied`], or what the command
/// made, which the caller names afterwards. `#[non_exhaustive]`, as [`Command`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Done {
    /// The command was applied, or, for [`Command::CloseWindow`], asked of the window's client.
    Applied,
    /// [`Command::AddOutput`] added this output.
    OutputAdded(OutputId),
}

/// Why a command was refused: one variant per reason, so that a caller tells them apart without
/// reading a sentence. Its text ([`Display`](fmt::Display)) is the sentence callers show, MCP's
/// agents included, and Yuna's one copy of it: the layout's reasons hold no text, and the
/// compositor turns each into its variant here (ADR-0082 item 23). Each reason the layout gives
/// has its variant, whether a command reaches it today or not. Two carry a reason made where it
/// is found: an output's value out of its range, in the words the command line's `--output`
/// gives too, and a renderer's failure, in the renderer's.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// No seat has this id.
    UnknownSeat(SeatId),
    /// No output has this id.
    UnknownOutput(OutputId),
    /// No window has this id.
    UnknownWindow(WindowId),
    /// The caller's seat has no workspace of this name.
    UnknownWorkspace(String),
    /// The window is not one of the caller's seat: it is another seat's, or none at all, which
    /// the caller is not told apart.
    WindowNotOnSeat(WindowId, SeatId),
    /// The output is not one of the caller's seat, another seat's or none.
    OutputNotOnSeat(OutputId, SeatId),
    /// A command on the focused window, and the caller's seat focuses none.
    NoFocusedWindow,
    /// The name or id is already used.
    AlreadyExists,
    /// A value is not finite, or out of its range.
    InvalidValue,
    /// The workspace still holds windows.
    NotEmpty,
    /// The output named is another seat's.
    OutputOfAnotherSeat,
    /// The caller's seat has no output, where a special workspace is shown on its active one
    /// ([`Command::ToggleSpecial`]).
    SeatWithoutOutput,
    /// The window's workspace is on no output, or its seat has none, so the window cannot be
    /// focused ([`Command::FocusWindow`], and the moves of a window named, which focus it first).
    WorkspaceWithoutOutput,
    /// The window is tiled, where only a floating window can be placed or given a size
    /// ([`Command::SetFloatingSize`]); a fullscreen window is tiled.
    WindowTiled,
    /// The window is pinned and was asked to be fullscreen; the caller unpins it first, as in
    /// Hyprland.
    PinnedNotFullscreen,
    /// In dwindle, another window's fullscreen holds the screen, and the window asked to be
    /// fullscreen or maximised may not take it ([`Command::SetFullscreen`],
    /// [`Command::SetFullWidth`]).
    ScreenHeld,
    /// The window to pin or unpin is not on the workspace its output shows: it is on a special
    /// workspace, a hidden one, or one without an output.
    PinnedOutsideShownWorkspace,
    /// The window to pin or unpin is not floating; a fullscreen window is tiled.
    PinnedNotFloating,
    /// The window is minimised, where the command moves or reshapes it in its layout
    /// ([`Command::SetFullscreen`], [`Command::SetFullWidth`], [`Command::SetFloating`],
    /// [`Command::SetFloatingSize`]): [`Command::FocusWindow`] brings it back first.
    WindowMinimised,
    /// The window is on no output, where it is placed on its output.
    WindowWithoutOutput,
    /// The window's output does not show it: its workspace is not shown, or a fullscreen window
    /// covers it.
    WindowNotShown,
    /// An output's value is out of its range: a size with no area, a rate, a scale or a VRR
    /// range ([`Command::AddOutput`], [`Command::ConfigureOutput`]). The reason says which, in
    /// the compositor's words, which its command line's `--output` gives too.
    InvalidOutputValue(String),
    /// The output would be wider or taller than the renderer allows: its
    /// `GL_MAX_RENDERBUFFER_SIZE`.
    OutputPastRendererLimit {
        /// The width asked, in physical pixels.
        width: u32,
        /// The height asked, in physical pixels.
        height: u32,
        /// The longest side the renderer allows, in physical pixels.
        limit: u32,
    },
    /// On an agent's seat, the output's side would pass the bound on an agent's outputs
    /// (ADR-0183).
    OutputSidePastBound {
        /// The width asked, in physical pixels.
        width: u32,
        /// The height asked, in physical pixels.
        height: u32,
        /// The longest side allowed, in physical pixels.
        most: u32,
    },
    /// On an agent's seat, Yuna's outputs, every seat's, would hold more pixels together than
    /// the bound on an agent's outputs, the pixels of so many outputs at 3840 × 2160 (ADR-0183).
    OutputPixelsPastBound {
        /// The width asked, in physical pixels.
        width: u32,
        /// The height asked, in physical pixels.
        height: u32,
        /// The pixels Yuna's outputs would hold together with it.
        total: u64,
        /// The most pixels they may hold together.
        most: u64,
        /// How many outputs at 3840 × 2160 hold `most` pixels.
        outputs: usize,
    },
    /// Yuna holds this many outputs already, the most it keeps.
    TooManyOutputs(usize),
    /// The output is its seat's last one, which a seat keeps while it lives
    /// ([`Command::RemoveOutput`]).
    LastOutputOfSeat(OutputId),
    /// The layout refuses the output's mode, for the reason it holds: most often an output that
    /// would pass the range of the layout's coordinates.
    OutputRefusedByLayout(Box<Refusal>),
    /// The renderer could not make what the command needs, an output's buffer; the reason is the
    /// renderer's.
    RendererFailed(String),
    /// On an agent's seat, the name of the workspace a command names ([`Command::workspace`])
    /// passes the bound on an agent's workspace names, in bytes of UTF-8 (ADR-0183).
    WorkspaceNamePastBound {
        /// The bytes of the name given.
        bytes: usize,
        /// The most bytes a name may take.
        most: usize,
    },
    /// The compositor has no dispatch for this command, or the IPC socket no request of this
    /// kind: what an older Yuna answers a newer caller. Yuna dispatches each of its commands;
    /// [`Command`] being `#[non_exhaustive]`, the dispatch still answers for a command it does not
    /// know.
    UnknownCommand,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::UnknownSeat(id) => write!(f, "no seat {}", id.0),
            Refusal::UnknownOutput(id) => write!(f, "no output {}", id.0),
            Refusal::UnknownWindow(id) => write!(f, "no window {}", id.0),
            Refusal::UnknownWorkspace(name) => write!(f, "no workspace named {name:?}"),
            Refusal::WindowNotOnSeat(window, seat) => {
                write!(f, "no window {} on seat {}", window.0, seat.0)
            }
            Refusal::OutputNotOnSeat(output, seat) => {
                write!(f, "no output {} on seat {}", output.0, seat.0)
            }
            Refusal::NoFocusedWindow => f.write_str("no window is focused"),
            Refusal::AlreadyExists => f.write_str("this id is already used"),
            Refusal::InvalidValue => f.write_str("a value is not finite or out of range"),
            Refusal::NotEmpty => f.write_str("it still holds windows"),
            Refusal::OutputOfAnotherSeat => f.write_str("the output belongs to another seat"),
            Refusal::SeatWithoutOutput => f.write_str("the seat has no output"),
            Refusal::WorkspaceWithoutOutput => f.write_str("the window's workspace has no output"),
            Refusal::WindowTiled => f.write_str("the window is tiled"),
            Refusal::PinnedNotFullscreen => f.write_str("a pinned window cannot be fullscreen"),
            Refusal::ScreenHeld => f.write_str("another window's fullscreen holds the screen"),
            Refusal::PinnedOutsideShownWorkspace => {
                f.write_str("only a window of a shown workspace can be pinned")
            }
            Refusal::PinnedNotFloating => f.write_str("only a floating window can be pinned"),
            Refusal::WindowMinimised => {
                f.write_str("the window is minimised: focus it to bring it back first")
            }
            Refusal::WindowWithoutOutput => f.write_str("the window is on no output"),
            Refusal::WindowNotShown => f.write_str("the window is not shown"),
            Refusal::InvalidOutputValue(reason) => f.write_str(reason),
            Refusal::OutputPastRendererLimit {
                width,
                height,
                limit,
            } => write!(
                f,
                "invalid output: an output of {width} × {height} pixels is larger than the \
                 renderer's limit of {limit}"
            ),
            Refusal::OutputSidePastBound {
                width,
                height,
                most,
            } => write!(
                f,
                "an output's side is {most} pixels at most: {width} × {height} was asked"
            ),
            Refusal::OutputPixelsPastBound {
                width,
                height,
                total,
                most,
                outputs,
            } => write!(
                f,
                "with an output of {width} × {height}, Yuna's outputs would hold {total} pixels \
                 together, past the {most} of {outputs} outputs at 3840 × 2160: make it smaller, \
                 or remove an output first"
            ),
            Refusal::TooManyOutputs(most) => {
                write!(f, "Yuna has {most} outputs already, the most it keeps")
            }
            Refusal::LastOutputOfSeat(output) => write!(
                f,
                "output {} is its seat's last one, and a seat keeps one while it lives",
                output.0
            ),
            Refusal::OutputRefusedByLayout(reason) => {
                write!(f, "invalid output: the layout refuses it: {reason}")
            }
            Refusal::RendererFailed(reason) => write!(f, "renderer: {reason}"),
            Refusal::WorkspaceNamePastBound { bytes, most } => write!(
                f,
                "a workspace's name is {most} bytes at most in UTF-8: this one takes {bytes}"
            ),
            Refusal::UnknownCommand => f.write_str("Yuna does not know this command"),
        }
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_says_what_was_not_found_by_its_id_or_name() {
        assert_eq!(
            Refusal::UnknownWindow(WindowId(7)).to_string(),
            "no window 7"
        );
        assert_eq!(
            Refusal::UnknownOutput(OutputId(2)).to_string(),
            "no output 2"
        );
        assert_eq!(Refusal::UnknownSeat(SeatId(3)).to_string(), "no seat 3");
        assert_eq!(
            Refusal::UnknownWorkspace("two".to_owned()).to_string(),
            "no workspace named \"two\""
        );
        assert_eq!(Refusal::NoFocusedWindow.to_string(), "no window is focused");
    }

    /// ADR-0183's commands name the window they act on, none for the focused one, and the
    /// output a window moves to, so that the compositor checks both are the caller's seat's.
    #[test]
    fn the_commands_of_adr_0183_name_their_window_and_output() {
        let (window, output) = (WindowId(7), OutputId(2));
        for named in [Some(window), None] {
            let commands = [
                Command::Minimise(named),
                Command::SetFloatingSize {
                    window: named,
                    width: 640,
                    height: 480,
                },
                Command::MoveWindowToOutput {
                    window: named,
                    output,
                },
            ];
            for command in commands {
                assert_eq!(command.window(), named, "{command:?}");
            }
        }
        let moved = Command::MoveWindowToOutput {
            window: None,
            output,
        };
        assert_eq!(moved.output(), Some(output));
        assert_eq!(Command::Minimise(Some(window)).output(), None);
        let sized = Command::SetFloatingSize {
            window: Some(window),
            width: 640,
            height: 480,
        };
        assert_eq!(sized.output(), None);
    }

    /// The output commands name the output they remove or configure, and none for an output
    /// added, so that the compositor checks it is the caller's seat's; none names a window.
    #[test]
    fn the_output_commands_name_the_output_they_change() {
        let output = OutputId(2);
        let settings = OutputSettings {
            rate: Some(120.0),
            ..OutputSettings::default()
        };
        let commands = [
            (Command::AddOutput(settings), None),
            (Command::RemoveOutput(output), Some(output)),
            (Command::ConfigureOutput { output, settings }, Some(output)),
        ];
        for (command, named) in commands {
            assert_eq!(command.output(), named, "{command:?}");
            assert_eq!(command.window(), None, "{command:?}");
            assert_eq!(command.workspace(), None, "{command:?}");
        }
    }

    /// Each command that names a workspace, a special one included, gives its name, which the
    /// compositor bounds on an agent's seat; the others name none.
    #[test]
    fn the_commands_that_name_a_workspace_give_its_name() {
        let name = "named";
        let named = [
            Command::FocusWorkspace(name.to_owned()),
            Command::AddWorkspace {
                name: name.to_owned(),
                output: Some(OutputId(1)),
            },
            Command::RemoveWorkspace(name.to_owned()),
            Command::MoveWindowToWorkspace {
                window: Some(WindowId(3)),
                workspace: name.to_owned(),
            },
            Command::ToggleSpecial(name.to_owned()),
            Command::MoveWindowToSpecial {
                window: None,
                special: name.to_owned(),
            },
        ];
        for command in named {
            assert_eq!(command.workspace(), Some(name), "{command:?}");
        }
        let unnamed = [
            Command::FocusWindow(WindowId(3)),
            Command::FocusWorkspaceRelative(Direction::Up),
            Command::MoveWindowToOutput {
                window: None,
                output: OutputId(1),
            },
            Command::SetTiling(Tiling::Dwindle),
            Command::Minimise(None),
        ];
        for command in unnamed {
            assert_eq!(command.workspace(), None, "{command:?}");
        }
    }

    /// The sentence of every reason, which MCP's agents read: changing one changes the contract.
    #[test]
    fn every_refusal_has_its_sentence() {
        let sentences = [
            (Refusal::UnknownSeat(SeatId(3)), "no seat 3"),
            (Refusal::UnknownOutput(OutputId(2)), "no output 2"),
            (Refusal::UnknownWindow(WindowId(7)), "no window 7"),
            (
                Refusal::UnknownWorkspace("two".to_owned()),
                "no workspace named \"two\"",
            ),
            (
                Refusal::WindowNotOnSeat(WindowId(7), SeatId(3)),
                "no window 7 on seat 3",
            ),
            (
                Refusal::OutputNotOnSeat(OutputId(2), SeatId(3)),
                "no output 2 on seat 3",
            ),
            (Refusal::NoFocusedWindow, "no window is focused"),
            (Refusal::AlreadyExists, "this id is already used"),
            (
                Refusal::InvalidValue,
                "a value is not finite or out of range",
            ),
            (Refusal::NotEmpty, "it still holds windows"),
            (
                Refusal::OutputOfAnotherSeat,
                "the output belongs to another seat",
            ),
            (Refusal::SeatWithoutOutput, "the seat has no output"),
            (
                Refusal::WorkspaceWithoutOutput,
                "the window's workspace has no output",
            ),
            (Refusal::WindowTiled, "the window is tiled"),
            (
                Refusal::PinnedNotFullscreen,
                "a pinned window cannot be fullscreen",
            ),
            (
                Refusal::ScreenHeld,
                "another window's fullscreen holds the screen",
            ),
            (
                Refusal::PinnedOutsideShownWorkspace,
                "only a window of a shown workspace can be pinned",
            ),
            (
                Refusal::PinnedNotFloating,
                "only a floating window can be pinned",
            ),
            (
                Refusal::WindowMinimised,
                "the window is minimised: focus it to bring it back first",
            ),
            (Refusal::WindowWithoutOutput, "the window is on no output"),
            (Refusal::WindowNotShown, "the window is not shown"),
            (
                Refusal::InvalidOutputValue("a scale of 9 is outside 0.25–8".to_owned()),
                "a scale of 9 is outside 0.25–8",
            ),
            (
                Refusal::OutputPastRendererLimit {
                    width: 20_000,
                    height: 10,
                    limit: 16_384,
                },
                "invalid output: an output of 20000 × 10 pixels is larger than the renderer's \
                 limit of 16384",
            ),
            (
                Refusal::OutputSidePastBound {
                    width: 8_193,
                    height: 1,
                    most: 8_192,
                },
                "an output's side is 8192 pixels at most: 8193 × 1 was asked",
            ),
            (
                Refusal::OutputPixelsPastBound {
                    width: 3_840,
                    height: 2_161,
                    total: 132_714_240,
                    most: 132_710_400,
                    outputs: 16,
                },
                "with an output of 3840 × 2161, Yuna's outputs would hold 132714240 pixels \
                 together, past the 132710400 of 16 outputs at 3840 × 2160: make it smaller, or \
                 remove an output first",
            ),
            (
                Refusal::TooManyOutputs(16),
                "Yuna has 16 outputs already, the most it keeps",
            ),
            (
                Refusal::LastOutputOfSeat(OutputId(2)),
                "output 2 is its seat's last one, and a seat keeps one while it lives",
            ),
            (
                Refusal::OutputRefusedByLayout(Box::new(Refusal::InvalidValue)),
                "invalid output: the layout refuses it: a value is not finite or out of range",
            ),
            (
                Refusal::RendererFailed("cannot allocate an output's buffer: no memory".to_owned()),
                "renderer: cannot allocate an output's buffer: no memory",
            ),
            (
                Refusal::WorkspaceNamePastBound {
                    bytes: 257,
                    most: 256,
                },
                "a workspace's name is 256 bytes at most in UTF-8: this one takes 257",
            ),
            (Refusal::UnknownCommand, "Yuna does not know this command"),
        ];
        for (refusal, sentence) in sentences {
            // Names every variant: one added fails to compile here, which points to the list
            // above, where its sentence goes.
            match refusal {
                Refusal::UnknownSeat(_)
                | Refusal::UnknownOutput(_)
                | Refusal::UnknownWindow(_)
                | Refusal::UnknownWorkspace(_)
                | Refusal::WindowNotOnSeat(..)
                | Refusal::OutputNotOnSeat(..)
                | Refusal::NoFocusedWindow
                | Refusal::AlreadyExists
                | Refusal::InvalidValue
                | Refusal::NotEmpty
                | Refusal::OutputOfAnotherSeat
                | Refusal::SeatWithoutOutput
                | Refusal::WorkspaceWithoutOutput
                | Refusal::WindowTiled
                | Refusal::PinnedNotFullscreen
                | Refusal::ScreenHeld
                | Refusal::PinnedOutsideShownWorkspace
                | Refusal::PinnedNotFloating
                | Refusal::WindowMinimised
                | Refusal::WindowWithoutOutput
                | Refusal::WindowNotShown
                | Refusal::InvalidOutputValue(_)
                | Refusal::OutputPastRendererLimit { .. }
                | Refusal::OutputSidePastBound { .. }
                | Refusal::OutputPixelsPastBound { .. }
                | Refusal::TooManyOutputs(_)
                | Refusal::LastOutputOfSeat(_)
                | Refusal::OutputRefusedByLayout(_)
                | Refusal::RendererFailed(_)
                | Refusal::WorkspaceNamePastBound { .. }
                | Refusal::UnknownCommand => {}
            }
            assert_eq!(refusal.to_string(), sentence);
        }
    }
}
