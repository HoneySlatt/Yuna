//! The dispatch of `yuna-ipc`'s commands: each [`Command`] turned into the layout's operations for
//! its [`Caller`]'s seat, into a request to a window's client, or, to minimise, into the path a
//! client's own minimising takes; a floating window given a size is also owed a configure
//! ([ADR-0146](../../../docs/adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md)).

use yuna_ipc::{Caller, Command, Refusal};
use yuna_layout::{Layout, LayoutError};
use yuna_motion::Change;
use yuna_types::{SeatId, Size, WindowId};

use crate::state::State;

/// Runs `command` for `caller` (`Compositor::command`). What changed the layout arms every
/// output's next refresh; a command refused before it changed anything arms nothing.
pub(crate) fn run(state: &mut State, caller: Caller, command: Command) -> Result<(), Refusal> {
    check_reach(&state.layout, caller.seat, &command)?;
    // Asked of the window's client: the layout changes when the client closes it.
    if let Command::CloseWindow(window) = command {
        let window = target(&state.layout, caller.seat, window)?;
        return state.close_window(window);
    }
    // The path a client's own minimising takes, so that a window minimises one way whoever asks
    // (ADR-0168): beyond the layout's operation, the window stops waiting for a hidden window's
    // frame callbacks at once, not at the next arrangement.
    if let Command::Minimise(window) = command {
        let window = target(&state.layout, caller.seat, window)?;
        return state.minimise_window(window);
    }
    // Beyond the layout's ask, the window is owed a configure even when it is asked that size
    // already, so that its client's answer ends the ask (`State::set_floating_size`).
    if let Command::SetFloatingSize {
        window,
        width,
        height,
    } = command
    {
        let window = target(&state.layout, caller.seat, window)?;
        // Exact: every `u32` is an `f64`. The layout refuses 0 and what passes its bound.
        let size = Size {
            w: f64::from(width),
            h: f64::from(height),
        };
        return state.set_floating_size(window, size);
    }
    let moved = crate::events::moved_by(state, caller.seat, &command);
    let applied = apply_to_layout(&mut state.layout, caller.seat, command);
    if applied.changed {
        state.mark_layout_changed(Change::Animated);
        for window in moved {
            state.events.window_moved(window);
        }
    }
    applied.result
}

/// What a command did to the layout: its answer, and whether the layout changed. A refused
/// operation leaves the layout as it was.
struct Applied {
    result: Result<(), Refusal>,
    changed: bool,
}

impl Applied {
    /// One operation's answer: the layout changed if it was done.
    fn of(result: Result<(), LayoutError>) -> Applied {
        Applied {
            changed: result.is_ok(),
            result: result.map_err(refusal),
        }
    }
}

/// The layout's operations for `command` on `seat`'s behalf.
fn apply_to_layout(layout: &mut Layout, seat: SeatId, command: Command) -> Applied {
    let done = match command {
        Command::FocusWindow(window) => layout.focus_window(window),
        Command::Focus(direction) => layout.focus(seat, direction),
        Command::FocusOutput(output) => layout.focus_output(seat, output),
        Command::FocusWorkspace(name) => layout.focus_workspace(seat, &name),
        Command::FocusWorkspaceRelative(direction) => {
            layout.focus_workspace_relative(seat, direction)
        }
        Command::MoveFocused(direction) => layout.move_focused(seat, direction),
        Command::AddWorkspace { name, output } => layout.add_workspace(seat, &name, output),
        Command::RemoveWorkspace(name) => layout.remove_workspace(seat, &name),
        Command::MoveWindowToWorkspace { window, workspace } => {
            return move_named(layout, seat, window, |layout| {
                layout.move_to_workspace(seat, &workspace)
            });
        }
        Command::ToggleSpecial(name) => layout.toggle_special(seat, &name),
        Command::MoveWindowToSpecial { window, special } => {
            return move_named(layout, seat, window, |layout| {
                layout.move_to_special(seat, &special)
            });
        }
        Command::MoveWindowToOutput { window, output } => {
            return move_named(layout, seat, window, |layout| {
                layout.move_to_output(seat, output)
            });
        }
        Command::SetTiling(tiling) => layout.set_tiling(seat, tiling),
        Command::SetFullWidth { window, on } => {
            return on_window(layout, seat, window, |layout, window| {
                layout.set_full_width(window, on)
            });
        }
        Command::SetFullscreen { window, on } => {
            return on_window(layout, seat, window, |layout, window| {
                layout.set_fullscreen(window, on)
            });
        }
        Command::SetFloating { window, on } => {
            return on_window(layout, seat, window, |layout, window| {
                layout.set_floating(window, on)
            });
        }
        // `CloseWindow`, `Minimise` and `SetFloatingSize` are answered by `run` before the layout
        // is reached.
        // `Command` is `#[non_exhaustive]` for the programs outside the workspace that match on
        // it; a variant added there is dispatched here in the same change, and tested.
        _ => {
            return Applied {
                result: Err(Refusal::UnknownCommand),
                changed: false,
            };
        }
    };
    Applied::of(done)
}

/// Refuses a command that names a window or an output of another seat than `seat`'s, or one the
/// layout does not hold, alike: a caller reaches its own seat alone (ADR-0138, ADR-0146).
fn check_reach(layout: &Layout, seat: SeatId, command: &Command) -> Result<(), Refusal> {
    if let Some(window) = command.window()
        && layout.seat_of_window(window) != Some(seat)
    {
        return Err(Refusal::WindowNotOnSeat(window, seat));
    }
    if let Some(output) = command.output()
        && layout.seat_of_output(output) != Some(seat)
    {
        return Err(Refusal::OutputNotOnSeat(output, seat));
    }
    Ok(())
}

/// Does `step` to the window a command names, or to the one `seat` focuses.
fn on_window(
    layout: &mut Layout,
    seat: SeatId,
    window: Option<WindowId>,
    step: impl FnOnce(&mut Layout, WindowId) -> Result<(), LayoutError>,
) -> Applied {
    match target(layout, seat, window) {
        Ok(window) => Applied::of(step(layout, window)),
        Err(refused) => Applied {
            result: Err(refused),
            changed: false,
        },
    }
}

/// Focuses `window` when one is named, then moves the focused window with `step`; refused when
/// none is named and `seat` focuses none. A window named is the caller's own (`check_reach`):
/// once it is focused, the layout refuses its move only for an unknown seat, or an output not the
/// seat's for a move to an output, which that check excludes too, so a refused move never leaves
/// the focus changed.
fn move_named(
    layout: &mut Layout,
    seat: SeatId,
    window: Option<WindowId>,
    step: impl FnOnce(&mut Layout) -> Result<(), LayoutError>,
) -> Applied {
    let focused = match window {
        Some(window) => layout.focus_window(window),
        None if layout.focused(seat).is_some() => Ok(()),
        None => {
            return Applied {
                result: Err(Refusal::NoFocusedWindow),
                changed: false,
            };
        }
    };
    match focused {
        Ok(()) => Applied::of(step(layout)),
        Err(error) => Applied::of(Err(error)),
    }
}

/// The window a command names, or the one `seat` focuses.
fn target(layout: &Layout, seat: SeatId, window: Option<WindowId>) -> Result<WindowId, Refusal> {
    match window {
        Some(window) => Ok(window),
        None => layout.focused(seat).ok_or(Refusal::NoFocusedWindow),
    }
}

/// The refusal a caller sees for what the layout refused: each of the layout's reasons has its
/// own. The match has no catch-all arm, so that a reason added to the layout fails to compile
/// here until it has its refusal.
pub(crate) fn refusal(error: LayoutError) -> Refusal {
    match error {
        LayoutError::UnknownSeat(seat) => Refusal::UnknownSeat(seat),
        LayoutError::UnknownOutput(output) => Refusal::UnknownOutput(output),
        LayoutError::UnknownWindow(window) => Refusal::UnknownWindow(window),
        LayoutError::UnknownWorkspace(name) => Refusal::UnknownWorkspace(name),
        LayoutError::AlreadyExists => Refusal::AlreadyExists,
        LayoutError::InvalidValue => Refusal::InvalidValue,
        LayoutError::NotEmpty => Refusal::NotEmpty,
        LayoutError::OutputOfAnotherSeat => Refusal::OutputOfAnotherSeat,
        LayoutError::SeatWithoutOutput => Refusal::SeatWithoutOutput,
        LayoutError::WorkspaceWithoutOutput => Refusal::WorkspaceWithoutOutput,
        LayoutError::WindowTiled => Refusal::WindowTiled,
        LayoutError::PinnedNotFullscreen => Refusal::PinnedNotFullscreen,
        LayoutError::ScreenHeld => Refusal::ScreenHeld,
        LayoutError::PinnedOutsideShownWorkspace => Refusal::PinnedOutsideShownWorkspace,
        LayoutError::PinnedNotFloating => Refusal::PinnedNotFloating,
        LayoutError::WindowMinimised => Refusal::WindowMinimised,
    }
}

#[cfg(test)]
mod tests {
    use yuna_types::{OutputId, SeatId, WindowId};

    use super::*;

    /// Each reason the layout gives becomes the refusal of the same reason, with what it names:
    /// `yuna_ipc::Refusal` alone writes the sentence callers read.
    #[test]
    fn a_refusal_from_the_layout_keeps_its_reason() {
        let reasons = [
            (
                LayoutError::UnknownSeat(SeatId(7)),
                Refusal::UnknownSeat(SeatId(7)),
            ),
            (
                LayoutError::UnknownOutput(OutputId(8)),
                Refusal::UnknownOutput(OutputId(8)),
            ),
            (
                LayoutError::UnknownWindow(WindowId(9)),
                Refusal::UnknownWindow(WindowId(9)),
            ),
            (
                LayoutError::UnknownWorkspace("code".to_owned()),
                Refusal::UnknownWorkspace("code".to_owned()),
            ),
            (LayoutError::AlreadyExists, Refusal::AlreadyExists),
            (LayoutError::InvalidValue, Refusal::InvalidValue),
            (LayoutError::NotEmpty, Refusal::NotEmpty),
            (
                LayoutError::OutputOfAnotherSeat,
                Refusal::OutputOfAnotherSeat,
            ),
            (LayoutError::SeatWithoutOutput, Refusal::SeatWithoutOutput),
            (
                LayoutError::WorkspaceWithoutOutput,
                Refusal::WorkspaceWithoutOutput,
            ),
            (LayoutError::WindowTiled, Refusal::WindowTiled),
            (
                LayoutError::PinnedNotFullscreen,
                Refusal::PinnedNotFullscreen,
            ),
            (LayoutError::ScreenHeld, Refusal::ScreenHeld),
            (
                LayoutError::PinnedOutsideShownWorkspace,
                Refusal::PinnedOutsideShownWorkspace,
            ),
            (LayoutError::PinnedNotFloating, Refusal::PinnedNotFloating),
            (LayoutError::WindowMinimised, Refusal::WindowMinimised),
        ];
        for (error, expected) in reasons {
            // Lists every variant, so that a reason added to the layout is added above too.
            match error {
                LayoutError::UnknownSeat(_)
                | LayoutError::UnknownOutput(_)
                | LayoutError::UnknownWindow(_)
                | LayoutError::UnknownWorkspace(_)
                | LayoutError::AlreadyExists
                | LayoutError::InvalidValue
                | LayoutError::NotEmpty
                | LayoutError::OutputOfAnotherSeat
                | LayoutError::SeatWithoutOutput
                | LayoutError::WorkspaceWithoutOutput
                | LayoutError::WindowTiled
                | LayoutError::PinnedNotFullscreen
                | LayoutError::ScreenHeld
                | LayoutError::PinnedOutsideShownWorkspace
                | LayoutError::PinnedNotFloating
                | LayoutError::WindowMinimised => {}
            }
            assert_eq!(refusal(error), expected);
        }
    }
}
