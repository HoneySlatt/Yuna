//! The dispatch of `yuna-ipc`'s commands: each [`Command`] turned into the layout's operations for
//! its [`Caller`]'s seat, into a request to a window's client, into the path a client's own
//! minimising takes, or into an output added, configured or removed; a floating window given a
//! size is also owed a configure
//! ([ADR-0146](../../../docs/adr/0146-the-compositors-interface-yuna-types-and-yuna-ipcs-commands.md)).
//!
//! It holds the bounds on what an agent's seat asks, every seat's but the owner's, through MCP or
//! any other way: an output's side, all of Yuna's outputs' pixels together, and the name of every
//! workspace a command names
//! ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
//! An output's values are read here too, from a command's [`OutputSettings`]; MCP's
//! `seat create` reads and bounds its first output's with the same functions.

use yuna_ipc::{Caller, Command, Done, OutputSettings, Refusal};
use yuna_layout::{Layout, LayoutError};
use yuna_motion::Change;
use yuna_types::{OutputId, SeatId, Size, WindowId};

use crate::colour::description::PG32UCDM;
use crate::output::{InvalidOutput, MAX_OUTPUTS, OutputMode};
use crate::state::{OWNER_SEAT, State};

/// The longest side of an output an agent's seat adds or configures: 8,192 pixels, twice a 4K
/// monitor's width and over any monitor's height, where a buffer of 8,192 × 8,192 takes
/// 256 MiB. The renderer's own limit, 16,384 on llvmpipe, would let one output take 1 GiB.
pub const MAX_OUTPUT_SIDE: u32 = 8_192;

/// The most pixels all of Yuna's outputs, every seat's, hold together once an agent's seat has
/// added or configured one: those of [`MAX_OUTPUTS`] outputs at 3840 × 2160, 132,710,400, whose
/// buffers take about 530 MB at 4 bytes a pixel. Without it, 16 outputs at [`MAX_OUTPUT_SIDE`]
/// would take 4 GiB.
pub const MAX_OUTPUT_PIXELS: u64 = MAX_OUTPUTS as u64 * 3_840 * 2_160;

/// The most bytes of a workspace's name an agent's seat gives, in UTF-8: 256, as a keyboard
/// layout's name ([`MAX_LAYOUT_NAME`](crate::MAX_LAYOUT_NAME)), more than a person reads at a
/// glance. MCP's `windows`, `workspaces` and `seat list` repeat a workspace's name for each window
/// or workspace that has it, up to thousands in one reply: a name bounded by a request's line
/// alone, 1 MiB, would make one reply gigabytes.
pub const MAX_WORKSPACE_NAME: usize = 256;

/// Runs `command` for `caller` (`Compositor::command`). What changed the layout arms every
/// output's next refresh; a command refused before it changed anything arms nothing.
pub(crate) fn run(state: &mut State, caller: Caller, command: Command) -> Result<Done, Refusal> {
    let seat = caller.seat;
    // First, so that a caller of a seat Yuna does not hold, or no longer holds, learns that
    // alone, whatever the command names.
    if state.seat(seat).is_none() {
        return Err(Refusal::UnknownSeat(seat));
    }
    // Before the reach, so that a name past its bound is refused as such whatever window or
    // output the command names, as MCP's `workspaces` refused it before the dispatch bounded it.
    if is_agents(seat)
        && let Some(name) = command.workspace()
    {
        check_workspace_name(name)?;
    }
    check_reach(&state.layout, seat, &command)?;
    match command {
        // Asked of the window's client: the layout changes when the client closes it.
        Command::CloseWindow(window) => {
            let window = target(&state.layout, seat, window)?;
            state.close_window(window)?;
        }
        // The path a client's own minimising takes, so that a window minimises one way whoever
        // asks (ADR-0168): beyond the layout's operation, the window stops waiting for a hidden
        // window's frame callbacks at once, not at the next arrangement.
        Command::Minimise(window) => {
            let window = target(&state.layout, seat, window)?;
            state.minimise_window(window)?;
        }
        // Beyond the layout's ask, the window is owed a configure even when it is asked that
        // size already, so that its client's answer ends the ask (`State::set_floating_size`).
        Command::SetFloatingSize {
            window,
            width,
            height,
        } => {
            let window = target(&state.layout, seat, window)?;
            // Exact: every `u32` is an `f64`. The layout refuses 0 and what passes its bound.
            let size = Size {
                w: f64::from(width),
                h: f64::from(height),
            };
            state.set_floating_size(window, size)?;
        }
        Command::AddOutput(settings) => {
            let mode = new_output_mode(settings, state.default_output)?;
            if is_agents(seat) {
                check_agent_output(state, &mode, None)?;
            }
            return state.add_output(seat, mode).map(Done::OutputAdded);
        }
        Command::RemoveOutput(output) => state.remove_output(output)?,
        Command::ConfigureOutput { output, settings } => {
            // The output is the caller's seat's (`check_reach`), so Yuna holds it.
            let own = state
                .output_index(output)
                .map(|index| state.outputs[index].mode)
                .ok_or(Refusal::UnknownOutput(output))?;
            let mode = configured_output_mode(own, settings)?;
            if is_agents(seat) {
                check_agent_output(state, &mode, Some(output))?;
            }
            state.configure_output(output, mode)?;
        }
        command => {
            let moved = crate::events::moved_by(state, seat, &command);
            let applied = apply_to_layout(&mut state.layout, seat, command);
            if applied.changed {
                state.mark_layout_changed(Change::Animated);
                for window in moved {
                    state.events.window_moved(window);
                }
            }
            applied.result?;
        }
    }
    Ok(Done::Applied)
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
        // `CloseWindow`, `Minimise`, `SetFloatingSize` and the output commands are answered by
        // `run` before the layout is reached.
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

/// Whether `seat` is an agent's: every seat but the owner's, whose asks ADR-0183 bounds.
fn is_agents(seat: SeatId) -> bool {
    seat != OWNER_SEAT
}

/// Refuses a workspace's name past [`MAX_WORKSPACE_NAME`] bytes, the bound on an agent's seat
/// for every workspace a command names.
fn check_workspace_name(name: &str) -> Result<(), Refusal> {
    if name.len() > MAX_WORKSPACE_NAME {
        return Err(Refusal::WorkspaceNamePastBound {
            bytes: name.len(),
            most: MAX_WORKSPACE_NAME,
        });
    }
    Ok(())
}

/// The mode of an output added with `settings`: each value left out is `default`'s, its VRR
/// range only when no rate is given either, since a range belongs with its rate and a command
/// that gives its own rate asks for no VRR. `hdr: true` announces the PG32UCDM's colours, the
/// one monitor Yuna knows; `false` none; left out, `default`'s. MCP's `seat create` reads its
/// first output's mode here too.
pub(crate) fn new_output_mode(
    settings: OutputSettings,
    default: OutputMode,
) -> Result<OutputMode, Refusal> {
    let default_vrr = settings.rate.is_none().then(|| default.vrr_min()).flatten();
    checked_mode(
        OutputMode::new(
            settings.width.unwrap_or(default.width()),
            settings.height.unwrap_or(default.height()),
            settings.rate.unwrap_or(default.rate()),
            settings.scale.unwrap_or(default.scale().get()),
        ),
        settings.vrr_min.or(default_vrr),
        settings.hdr,
        default,
    )
}

/// The mode `settings` gives an output whose mode is `own`: each value left out is its own, its
/// VRR range included when another rate is given, so that a change of rate alone keeps VRR on;
/// `vrr_min: 0` runs it at a fixed rate; and `hdr` as [`new_output_mode`] reads it.
fn configured_output_mode(
    own: OutputMode,
    settings: OutputSettings,
) -> Result<OutputMode, Refusal> {
    checked_mode(
        OutputMode::new(
            settings.width.unwrap_or(own.width()),
            settings.height.unwrap_or(own.height()),
            settings.rate.unwrap_or(own.rate()),
            settings.scale.unwrap_or(own.scale().get()),
        ),
        match settings.vrr_min {
            Some(0.0) => None,
            Some(min) => Some(min),
            None => own.vrr_min(),
        },
        settings.hdr,
        own,
    )
}

/// `mode`, a mode just made, under VRR from `vrr_min` and announcing what `hdr` says: `true` the
/// PG32UCDM's colours, the one monitor Yuna knows, `false` none, and left out `default`'s. A
/// mode refused on the way is refused with its reason.
fn checked_mode(
    mode: Result<OutputMode, InvalidOutput>,
    vrr_min: Option<f64>,
    hdr: Option<bool>,
    default: OutputMode,
) -> Result<OutputMode, Refusal> {
    let refused = |reason: InvalidOutput| Refusal::InvalidOutputValue(reason.0);
    let mut mode = mode.map_err(refused)?;
    if let Some(min) = vrr_min {
        mode = mode.with_vrr(min).map_err(refused)?;
    }
    let monitor = match hdr {
        Some(true) => Some(PG32UCDM),
        Some(false) => None,
        None => default.hdr(),
    };
    if let Some(monitor) = monitor {
        mode = mode.with_hdr(monitor);
    }
    Ok(mode)
}

/// Refuses an output of `mode` on an agent's seat, a new one or `replacing`'s new mode, when its
/// side passes [`MAX_OUTPUT_SIDE`] or when it makes Yuna's outputs hold more than
/// [`MAX_OUTPUT_PIXELS`] together: checked before anything is made or changed.
fn check_agent_output(
    state: &State,
    mode: &OutputMode,
    replacing: Option<OutputId>,
) -> Result<(), Refusal> {
    let size = |mode: &OutputMode| (mode.width(), mode.height());
    let replaced = replacing.and_then(|id| {
        let index = state.output_index(id)?;
        Some(size(&state.outputs[index].mode))
    });
    let others = state
        .outputs
        .iter()
        .filter(|output| Some(output.id) != replacing)
        .map(|output| size(&output.mode));
    agent_output_fits(size(mode), others, replaced)
}

/// Refuses an output of `size`, in pixels, on an agent's seat, beside outputs of the sizes
/// `others`, when a side passes [`MAX_OUTPUT_SIDE`], or when all of them together pass
/// [`MAX_OUTPUT_PIXELS`] and the output adds pixels: `replaced` is the size of an output
/// configured before its change, and a change that adds none to it, a rate alone or a smaller
/// size, is taken even past the bound, which the owner's outputs, unbounded, may have passed.
/// MCP's `seat create` checks its first output here too.
pub(crate) fn agent_output_fits(
    size: (u32, u32),
    others: impl Iterator<Item = (u32, u32)>,
    replaced: Option<(u32, u32)>,
) -> Result<(), Refusal> {
    let (width, height) = size;
    if width > MAX_OUTPUT_SIDE || height > MAX_OUTPUT_SIDE {
        return Err(Refusal::OutputSidePastBound {
            width,
            height,
            most: MAX_OUTPUT_SIDE,
        });
    }
    let pixels = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
    let total = others.map(pixels).sum::<u64>() + pixels(size);
    let adds_pixels = replaced.is_none_or(|replaced| pixels(size) > pixels(replaced));
    if total > MAX_OUTPUT_PIXELS && adds_pixels {
        return Err(Refusal::OutputPixelsPastBound {
            width,
            height,
            total,
            most: MAX_OUTPUT_PIXELS,
            outputs: MAX_OUTPUTS,
        });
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

    /// A side of 8,192 is taken and one more refused; the pixels of every output together are
    /// taken up to the bound and refused one row of 8,192 past it, the output's own counted.
    #[test]
    fn an_agents_output_is_bounded_by_its_side_and_all_outputs_pixels() {
        let none = std::iter::empty;
        assert!(agent_output_fits((MAX_OUTPUT_SIDE, 1), none(), None).is_ok());
        assert_eq!(
            agent_output_fits((MAX_OUTPUT_SIDE + 1, 1), none(), None),
            Err(Refusal::OutputSidePastBound {
                width: MAX_OUTPUT_SIDE + 1,
                height: 1,
                most: MAX_OUTPUT_SIDE
            })
        );
        assert!(agent_output_fits((1, MAX_OUTPUT_SIDE + 1), none(), None).is_err());
        let full = (MAX_OUTPUT_SIDE, MAX_OUTPUT_SIDE);
        let rows = ((MAX_OUTPUT_PIXELS - 8_192 * 8_192) / 8_192) as u32;
        let beside_full = || std::iter::once(full);
        assert!(agent_output_fits((MAX_OUTPUT_SIDE, rows), beside_full(), None).is_ok());
        assert!(agent_output_fits((MAX_OUTPUT_SIDE, rows + 1), beside_full(), None).is_err());
        let four_k = std::iter::repeat_n((3_840, 2_160), MAX_OUTPUTS - 1);
        assert!(agent_output_fits((3_840, 2_160), four_k.clone(), None).is_ok());
        assert_eq!(
            agent_output_fits((3_840, 2_161), four_k, None),
            Err(Refusal::OutputPixelsPastBound {
                width: 3_840,
                height: 2_161,
                total: MAX_OUTPUT_PIXELS + 3_840,
                most: MAX_OUTPUT_PIXELS,
                outputs: MAX_OUTPUTS
            })
        );
    }

    /// Past the pixels' bound, which the owner's outputs may pass, an agent's output configured
    /// is taken when it adds no pixels, at its own size or a smaller one, and refused one pixel
    /// larger; its side stays bounded. An output added past the bound is refused, however small.
    #[test]
    fn an_output_configured_past_the_pixels_bound_is_taken_when_it_adds_none() {
        let own = (1_920, 1_080);
        // The owner's outputs, which pass the bound alone.
        let owners = || std::iter::repeat_n((8_192, 8_192), 2);
        let past = 2 * 8_192 * 8_192 + 1_920 * 1_080;
        assert!(past > MAX_OUTPUT_PIXELS);
        assert_eq!(agent_output_fits(own, owners(), Some(own)), Ok(()));
        assert_eq!(agent_output_fits((1_280, 720), owners(), Some(own)), Ok(()));
        assert_eq!(
            agent_output_fits((1_921, 1_080), owners(), Some(own)),
            Err(Refusal::OutputPixelsPastBound {
                width: 1_921,
                height: 1_080,
                total: past + 1_080,
                most: MAX_OUTPUT_PIXELS,
                outputs: MAX_OUTPUTS
            })
        );
        // Taller and narrower, no more pixels: taken.
        assert_eq!(
            agent_output_fits((1_080, 1_920), owners(), Some(own)),
            Ok(())
        );
        assert!(matches!(
            agent_output_fits((MAX_OUTPUT_SIDE + 1, 1), owners(), Some(own)),
            Err(Refusal::OutputSidePastBound { .. })
        ));
        assert!(matches!(
            agent_output_fits((1, 1), owners(), None),
            Err(Refusal::OutputPixelsPastBound { .. })
        ));
    }

    /// A configured output keeps each value the command leaves out, its VRR range through a
    /// change of rate; `vrr_min: 0` makes its rate fixed. An added output takes the default's
    /// range only when no rate is given, and refuses a range of 0.
    #[test]
    fn an_outputs_values_left_out_are_its_own_or_the_defaults() {
        let own = OutputMode::new(1920, 1080, 144.0, 1.25)
            .and_then(|mode| mode.with_vrr(48.0))
            .expect("a mode")
            .with_hdr(PG32UCDM);
        let mut rate_alone = OutputSettings::default();
        rate_alone.rate = Some(120.0);
        let configured = configured_output_mode(own, rate_alone).expect("a new rate");
        assert_eq!(
            (
                configured.width(),
                configured.height(),
                configured.rate(),
                configured.scale().get(),
                configured.vrr_min(),
                configured.hdr(),
            ),
            (1920, 1080, 120.0, 1.25, Some(48.0), Some(PG32UCDM))
        );
        let mut fixed = OutputSettings::default();
        fixed.vrr_min = Some(0.0);
        fixed.hdr = Some(false);
        let configured = configured_output_mode(own, fixed).expect("a fixed rate");
        assert_eq!((configured.vrr_min(), configured.hdr()), (None, None));

        let added = new_output_mode(OutputSettings::default(), own).expect("the default");
        assert_eq!(added, own);
        let added = new_output_mode(rate_alone, own).expect("a rate of its own");
        assert_eq!((added.rate(), added.vrr_min()), (120.0, None));
        assert!(matches!(
            new_output_mode(fixed, own),
            Err(Refusal::InvalidOutputValue(_))
        ));
        let mut no_area = OutputSettings::default();
        no_area.width = Some(0);
        assert_eq!(
            new_output_mode(no_area, own),
            Err(Refusal::InvalidOutputValue(
                "an output of 0 × 1080 pixels has no area".to_owned()
            ))
        );
    }

    /// A workspace's name is taken up to its bound in bytes of UTF-8, and refused a byte past
    /// it, a character of two bytes counted as two.
    #[test]
    fn a_workspaces_name_is_bounded_in_bytes() {
        assert_eq!(
            check_workspace_name(&"a".repeat(MAX_WORKSPACE_NAME)),
            Ok(())
        );
        assert_eq!(
            check_workspace_name(&"é".repeat(MAX_WORKSPACE_NAME / 2 + 1)),
            Err(Refusal::WorkspaceNamePastBound {
                bytes: MAX_WORKSPACE_NAME + 2,
                most: MAX_WORKSPACE_NAME
            })
        );
    }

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
