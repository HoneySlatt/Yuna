//! The whole model: seats, their outputs and workspaces, and the operations on them.
//!
//! Each window's record names the workspace that holds it, by its id (`WindowRecord::workspace`),
//! so that finding a window (`Layout::find_window`, which every operation on a window and
//! [`Layout::window`] start with) reads its record, then looks for that id among its seat's
//! workspaces: its cost grows with the workspaces, never with their windows. The invariant: a
//! window's record names the one workspace that holds it. A window enters a workspace in three
//! places, and each sets its record there: it opens (`Layout::open_window`); a seat moves it
//! (`Layout::insert_window`, under every move to another workspace); its output's pinned windows
//! follow the workspace it shows (`gather_pinned`). Its record goes when it closes. An operation
//! that takes a window out of its workspace and puts it back in the same one, to float, tile or
//! make it fullscreen, leaves its record as it is. A workspace keeps its id for its life,
//! wherever it moves: to another output, out of view, among those without an output; so moving a
//! workspace leaves its windows' records true. [`Layout::check_invariants`] checks the index both
//! ways.
//!
//! A minimised window stays in its workspace, out of its layout, and its record keeps naming that
//! workspace: minimising and bringing it back move it within one workspace. Its record says it is
//! minimised too, so that asking costs no walk of the workspace.
//!
//! A window's state (floating, fullscreen, full width, pinned) is where it lies in its workspace,
//! so [`Layout::window`] reads it there, at a cost of that workspace's windows. A caller that needs
//! every window's state reads them in one walk ([`Layout::window_states`]); one that needs only
//! where a window is reads its place, which no window's state costs ([`Layout::window_place`]).
//! The invariants' check compares both with [`Layout::window`] for every window.

use std::collections::{HashMap, HashSet};

use rustc_hash::FxHashMap;

use crate::area::Area;
use crate::floating::Floating;
use crate::geometry::Scale;
use crate::ids::Ids;
use crate::scrolling::{ColumnWidth, Scrolling};
use crate::sizing::{Sizing, whole_size};
use crate::workspace::{Arranged, TilingLayout, Workspace};
use crate::{
    Direction, Layer, LayoutError, OpenOptions, Options, OutputConfig, OutputId, Placed, SeatId,
    ShownWorkspaces, Tiling, WindowId, WindowInfo, WindowPlace, WorkspaceId, WorkspaceInfo,
};
use yuna_types::{EPSILON, Point, Rect, Size};

/// The layout of every seat's windows. See the crate's documentation.
#[derive(Debug, Clone)]
pub struct Layout {
    options: Options,
    seats: Vec<Seat>,
    /// What the model knows of each window beyond its place.
    windows: Windows,
    /// The ids of the workspaces and columns the model creates, for all seats.
    ids: Ids,
}

/// Every window's record, by its id, hashed by rustc-hash: the ids are the caller's, never a
/// client's, and SipHash took a fifth of an operation's instructions (ADR-0160).
pub(crate) type Windows = FxHashMap<WindowId, WindowRecord>;

/// A window's state that does not depend on where it is, and the workspace that holds it.
#[derive(Debug, Clone)]
pub(crate) struct WindowRecord {
    seat: SeatId,
    /// The workspace that holds it: the index `Layout::find_window` reads, so that finding a
    /// window never walks the workspaces' windows (see the module's documentation).
    workspace: WorkspaceId,
    /// The window it is a dialog of, on the same seat.
    parent: Option<WindowId>,
    /// What decides its size: its client's limits and commits.
    pub sizing: Sizing,
    fake_fullscreen: bool,
    /// Where it last floated, relative to the working area, to float there again.
    floating_rect: Option<Rect>,
    /// It floated before going fullscreen, and floats again when it leaves fullscreen.
    float_after_fullscreen: bool,
    /// Its workspace holds it minimised, out of its layout: kept here too, so that asking whether
    /// a window is minimised costs a lookup, never a walk of its workspace's minimised windows.
    minimised: bool,
}

#[derive(Debug, Clone)]
struct Seat {
    id: SeatId,
    outputs: Vec<Output>,
    /// The index in `outputs` of the output the seat works on; 0 when it has none.
    active: usize,
    /// Workspaces whose outputs are all gone, kept with their windows until an output comes.
    detached: Vec<Workspace>,
    /// Special workspaces not shown.
    hidden_specials: Vec<Workspace>,
}

#[derive(Debug, Clone)]
struct Output {
    id: OutputId,
    rect: Rect,
    scale: Scale,
    /// Never empty after an operation: the model gives an output without one an unnamed one.
    workspaces: Vec<Workspace>,
    /// The index in `workspaces` of the one shown.
    shown: usize,
    /// The special workspace shown over it.
    special: Option<Workspace>,
}

impl Output {
    fn area<'a>(&self, gap: f64, windows: &'a Windows) -> Area<'a> {
        Area::new(self.rect, self.scale, gap, windows)
    }
}

/// Where a workspace is in its seat. Valid until the next change of the seat's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Output { output: usize, index: usize },
    ShownSpecial { output: usize },
    Detached(usize),
    HiddenSpecial(usize),
}

impl Slot {
    /// The index of the output the workspace is on, in its seat; none for a workspace without one.
    fn output(self) -> Option<usize> {
        match self {
            Slot::Output { output, .. } | Slot::ShownSpecial { output } => Some(output),
            Slot::Detached(_) | Slot::HiddenSpecial(_) => None,
        }
    }
}

/// What moves with a window from one workspace to another.
struct Moving {
    window: WindowId,
    floating: Option<Rect>,
    fullscreen: bool,
    /// Its column's width and full width, kept as niri keeps them.
    column: Option<(ColumnWidth, bool)>,
}

impl Layout {
    /// An empty model: no seat, no output, no window. Refused if an option is not finite or out
    /// of its range: a gap below 0 or above 1,000; a proportion below
    /// [`ColumnWidth::MIN_PROPORTION`] or above 1, or a fixed width above 100,000; an empty
    /// floating size, or one above 100,000.
    pub fn new(options: Options) -> Result<Layout, LayoutError> {
        let valid = options.gap.is_finite()
            && (0.0..=MAX_GAP).contains(&options.gap)
            && valid_width(options.default_width)
            && options.preset_widths.iter().all(|&w| valid_width(w))
            && valid_size(options.default_floating_size);
        if !valid {
            return Err(LayoutError::InvalidValue);
        }
        Ok(Layout {
            options,
            seats: Vec::new(),
            windows: Windows::default(),
            ids: Ids::default(),
        })
    }

    // ----- Lookups -----

    fn seat_index(&self, seat: SeatId) -> Result<usize, LayoutError> {
        self.seats
            .iter()
            .position(|s| s.id == seat)
            .ok_or(LayoutError::UnknownSeat(seat))
    }

    /// The seat and output index of `output`.
    fn output_index(&self, output: OutputId) -> Result<(usize, usize), LayoutError> {
        self.seats
            .iter()
            .enumerate()
            .find_map(|(si, s)| {
                s.outputs
                    .iter()
                    .position(|o| o.id == output)
                    .map(|oi| (si, oi))
            })
            .ok_or(LayoutError::UnknownOutput(output))
    }

    /// The seat index and slot of the workspace holding `window`, from the workspace its record
    /// names: its cost grows with the seats and the seat's workspaces, never with the windows.
    fn find_window(&self, window: WindowId) -> Result<(usize, Slot), LayoutError> {
        let record = self
            .windows
            .get(&window)
            .ok_or(LayoutError::UnknownWindow(window))?;
        let si = self.seat_index(record.seat)?;
        let slot = self
            .workspace_slot(si, record.workspace)
            .ok_or(LayoutError::UnknownWindow(window))?;
        Ok((si, slot))
    }

    /// The slot of workspace `id` in seat `si`; none if the seat does not hold it.
    fn workspace_slot(&self, si: usize, id: WorkspaceId) -> Option<Slot> {
        let seat = &self.seats[si];
        for (oi, output) in seat.outputs.iter().enumerate() {
            if let Some(index) = output.workspaces.iter().position(|w| w.id == id) {
                return Some(Slot::Output { output: oi, index });
            }
            if output.special.as_ref().is_some_and(|w| w.id == id) {
                return Some(Slot::ShownSpecial { output: oi });
            }
        }
        if let Some(i) = seat.detached.iter().position(|w| w.id == id) {
            return Some(Slot::Detached(i));
        }
        seat.hidden_specials
            .iter()
            .position(|w| w.id == id)
            .map(Slot::HiddenSpecial)
    }

    fn workspace(&self, si: usize, slot: Slot) -> &Workspace {
        let seat = &self.seats[si];
        match slot {
            Slot::Output { output, index } => &seat.outputs[output].workspaces[index],
            Slot::ShownSpecial { output } => seat.outputs[output].special.as_ref().expect(
                "a ShownSpecial slot is made only for an output showing a special workspace",
            ),
            Slot::Detached(i) => &seat.detached[i],
            Slot::HiddenSpecial(i) => &seat.hidden_specials[i],
        }
    }

    /// The workspace in `slot` and its area, when it has an output.
    fn workspace_mut(&mut self, si: usize, slot: Slot) -> (&mut Workspace, Option<Area<'_>>) {
        let (workspace, area, _) = self.workspace_and_ids_mut(si, slot);
        (workspace, area)
    }

    /// [`Layout::workspace_mut`], with the ids to give the columns an operation creates.
    fn workspace_and_ids_mut(
        &mut self,
        si: usize,
        slot: Slot,
    ) -> (&mut Workspace, Option<Area<'_>>, &mut Ids) {
        let gap = self.options.gap;
        let windows = &self.windows;
        let ids = &mut self.ids;
        let seat = &mut self.seats[si];
        match slot {
            Slot::Output { output, index } => {
                let output = &mut seat.outputs[output];
                let area = output.area(gap, windows);
                (&mut output.workspaces[index], Some(area), ids)
            }
            Slot::ShownSpecial { output } => {
                let output = &mut seat.outputs[output];
                let area = output.area(gap, windows);
                let special = output.special.as_mut().expect(
                    "a ShownSpecial slot is made only for an output showing a special workspace",
                );
                (special, Some(area), ids)
            }
            Slot::Detached(i) => (&mut seat.detached[i], None, ids),
            Slot::HiddenSpecial(i) => (&mut seat.hidden_specials[i], None, ids),
        }
    }

    /// The workspace a seat works in: the special one shown on its active output, else the
    /// workspace that output shows. None for a seat without an output.
    fn focused_slot(&self, si: usize) -> Option<Slot> {
        let seat = &self.seats[si];
        let output = seat.outputs.get(seat.active)?;
        Some(if output.special.is_some() {
            Slot::ShownSpecial {
                output: seat.active,
            }
        } else {
            Slot::Output {
                output: seat.active,
                index: output.shown,
            }
        })
    }

    /// The slot of the regular workspace named `name` in a seat.
    fn named_slot(&self, si: usize, name: &str) -> Option<Slot> {
        let seat = &self.seats[si];
        for (oi, output) in seat.outputs.iter().enumerate() {
            if let Some(index) = output
                .workspaces
                .iter()
                .position(|w| w.name.as_deref() == Some(name))
            {
                return Some(Slot::Output { output: oi, index });
            }
        }
        seat.detached
            .iter()
            .position(|w| w.name.as_deref() == Some(name))
            .map(Slot::Detached)
    }

    /// The slot of the regular workspace named `name`, created at the end of the seat's active
    /// output if it does not exist, or among the detached ones if the seat has no output.
    fn named_slot_or_create(&mut self, si: usize, name: &str) -> Slot {
        if let Some(slot) = self.named_slot(si, name) {
            return slot;
        }
        let tiling = self.options.default_tiling;
        let id = self.ids.new_workspace();
        let seat = &mut self.seats[si];
        match seat.outputs.get_mut(seat.active) {
            Some(output) => {
                let workspace = Workspace::new(id, Some(name.to_owned()), Some(output.id), tiling);
                output.workspaces.push(workspace);
                Slot::Output {
                    output: seat.active,
                    index: output.workspaces.len() - 1,
                }
            }
            None => {
                seat.detached
                    .push(Workspace::new(id, Some(name.to_owned()), None, tiling));
                Slot::Detached(seat.detached.len() - 1)
            }
        }
    }

    // ----- Keeping the tree tidy -----

    /// Shows workspace `index` on output `oi` of seat `si`; `tidy` then brings the output's pinned
    /// windows over to it. A special workspace shown over the output stays, as in Hyprland
    /// (`binds:hide_special_on_workspace_change` false).
    fn show(&mut self, si: usize, oi: usize, index: usize) {
        self.seats[si].outputs[oi].shown = index;
    }

    /// Hides the special workspace shown over output `oi`, if any, so that a window beneath it can
    /// have the focus.
    fn hide_special(&mut self, si: usize, oi: usize) {
        let seat = &mut self.seats[si];
        if let Some(special) = seat.outputs[oi].special.take() {
            seat.hidden_specials.push(special);
        }
    }

    /// Closes the special workspace in `slot` if its last window just left it, as Hyprland does
    /// (`misc:close_special_on_empty`), or was minimised there; one toggled on empty stays until
    /// toggled off.
    fn close_special_if_emptied(&mut self, si: usize, slot: Slot) {
        if let Slot::ShownSpecial { output } = slot
            && self.workspace(si, slot).arranges_nothing()
        {
            self.hide_special(si, output);
        }
    }

    /// Removes workspace `index` from output `oi`, first showing another one if it is shown, and
    /// returns it.
    fn take_workspace(&mut self, si: usize, oi: usize, index: usize) -> Workspace {
        let tiling = self.options.default_tiling;
        let output = &mut self.seats[si].outputs[oi];
        if output.workspaces.len() == 1 {
            let home = output.id;
            output.workspaces.push(Workspace::new(
                self.ids.new_workspace(),
                None,
                Some(home),
                tiling,
            ));
        }
        if self.seats[si].outputs[oi].shown == index {
            let other = if index > 0 { index - 1 } else { index + 1 };
            self.show(si, oi, other);
        }
        let gap = self.options.gap;
        let output = &mut self.seats[si].outputs[oi];
        // The pinned windows stay with the output, not with the workspace leaving it.
        gather_pinned(output, gap, &mut self.windows);
        let workspace = output.workspaces.remove(index);
        if output.shown > index {
            output.shown -= 1;
        }
        workspace
    }

    /// Runs after every change: removes the workspaces that have no reason to exist, gives every
    /// output the workspaces it must have, and puts every view back on its focused window.
    fn tidy(&mut self, si: usize) {
        let options = self.options.clone();
        let seat = &mut self.seats[si];
        for output in &mut seat.outputs {
            gather_pinned(output, options.gap, &mut self.windows);
            let last = output.workspaces.len().saturating_sub(1);
            for i in (0..output.workspaces.len()).rev() {
                let ws = &output.workspaces[i];
                let keep_last_empty = options.dynamic_workspaces && i == last;
                if ws.name.is_none() && ws.is_empty() && i != output.shown && !keep_last_empty {
                    output.workspaces.remove(i);
                    if output.shown > i {
                        output.shown -= 1;
                    }
                }
            }
            let needs_empty_last = options.dynamic_workspaces
                && output
                    .workspaces
                    .last()
                    .is_none_or(|w| w.name.is_some() || !w.is_empty());
            if needs_empty_last || output.workspaces.is_empty() {
                output.workspaces.push(Workspace::new(
                    self.ids.new_workspace(),
                    None,
                    Some(output.id),
                    options.default_tiling,
                ));
            }
            let area = output.area(options.gap, &self.windows);
            for workspace in &mut output.workspaces {
                workspace.fit_view(&area);
            }
            if let Some(special) = &mut output.special {
                special.fit_view(&area);
            }
        }
        seat.hidden_specials.retain(|w| !w.is_empty());
        seat.detached.retain(|w| w.name.is_some() || !w.is_empty());
        if seat.active >= seat.outputs.len() {
            seat.active = 0;
        }
        // A window floats back on leaving fullscreen only through `set_fullscreen`; fullscreen
        // ended any other way (focus moving in dwindle, a window joining its column, a tiling
        // switch) leaves it tiled, so the promise is dropped.
        let seat_id = seat.id;
        let stale: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, r)| r.seat == seat_id && r.float_after_fullscreen)
            .map(|(&w, _)| w)
            .filter(|&w| !self.window(w).is_some_and(|info| info.fullscreen))
            .collect();
        for window in stale {
            if let Some(record) = self.windows.get_mut(&window) {
                record.float_after_fullscreen = false;
            }
        }
    }

    // ----- Seats and outputs -----

    /// Adds a seat with no output.
    pub fn add_seat(&mut self, seat: SeatId) -> Result<(), LayoutError> {
        if self.seats.iter().any(|s| s.id == seat) {
            return Err(LayoutError::AlreadyExists);
        }
        self.seats.push(Seat {
            id: seat,
            outputs: Vec::new(),
            active: 0,
            detached: Vec::new(),
            hidden_specials: Vec::new(),
        });
        Ok(())
    }

    /// Removes a seat and its outputs. Refused while it holds windows: they are closed first.
    pub fn remove_seat(&mut self, seat: SeatId) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if self.windows.values().any(|r| r.seat == seat) {
            return Err(LayoutError::NotEmpty);
        }
        self.seats.remove(si);
        Ok(())
    }

    /// Adds an output to a seat. The seat's workspaces whose home is this output come back to it,
    /// unless they are unnamed and empty, and so do the workspaces left without an output; the
    /// one it showed when it was removed is shown again. Without any, it gets an unnamed one. The
    /// seat's first output becomes its active one.
    pub fn add_output(
        &mut self,
        seat: SeatId,
        output: OutputId,
        config: OutputConfig,
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if self.output_index(output).is_ok() {
            return Err(LayoutError::AlreadyExists);
        }
        let scale = Scale::new(config.scale).ok_or(LayoutError::InvalidValue)?;
        let rect = output_rect(
            config.position,
            config.physical_width,
            config.physical_height,
            scale,
        )?;
        let seat_ref = &mut self.seats[si];
        let mut workspaces: Vec<Workspace> = std::mem::take(&mut seat_ref.detached);
        seat_ref.outputs.push(Output {
            id: output,
            rect,
            scale,
            workspaces: Vec::new(),
            shown: 0,
            special: None,
        });
        let new = seat_ref.outputs.len() - 1;
        // Workspaces at home here come back from the seat's other outputs.
        for oi in 0..new {
            let mut index = 0;
            while index < self.seats[si].outputs[oi].workspaces.len() {
                let workspace = &self.seats[si].outputs[oi].workspaces[index];
                let comes_back = workspace.home == Some(output)
                    && (workspace.name.is_some() || !workspace.is_empty());
                if comes_back {
                    workspaces.push(self.take_workspace(si, oi, index));
                } else {
                    index += 1;
                }
            }
        }
        let area = self.seats[si].outputs[new].area(self.options.gap, &self.windows);
        for workspace in &mut workspaces {
            workspace.fit_view(&area);
        }
        let shown = workspaces
            .iter()
            .position(|w| w.was_shown_at_home && w.home == Some(output))
            .unwrap_or(0);
        for workspace in &mut workspaces {
            workspace.was_shown_at_home = false;
        }
        let new_output = &mut self.seats[si].outputs[new];
        new_output.workspaces = workspaces;
        new_output.shown = shown;
        self.tidy(si);
        Ok(())
    }

    /// Removes an output. Its workspaces move to the seat's active output, or another of its
    /// outputs, keeping this one as their home to come back to; with no output left, they wait,
    /// windows kept. A special workspace shown on it is hidden.
    pub fn remove_output(&mut self, output: OutputId) -> Result<(), LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let gap = self.options.gap;
        let seat = &mut self.seats[si];
        let removed = seat.outputs.remove(oi);
        if seat.active > oi || seat.active >= seat.outputs.len() {
            seat.active = seat.active.saturating_sub(1);
        }
        if let Some(special) = removed.special {
            seat.hidden_specials.push(special);
        }
        let shown = removed.shown;
        let mut workspaces = removed.workspaces;
        if let Some(workspace) = workspaces.get_mut(shown)
            && workspace.home == Some(output)
        {
            workspace.was_shown_at_home = true;
        }
        let Some(target) = seat.outputs.get_mut(seat.active) else {
            seat.detached.append(&mut workspaces);
            self.tidy(si);
            return Ok(());
        };
        // The pinned windows go with them; `tidy` brings them over to the workspace shown.
        let area = target.area(gap, &self.windows);
        for mut workspace in workspaces {
            workspace.fit_view(&area);
            target.workspaces.push(workspace);
        }
        self.tidy(si);
        Ok(())
    }

    /// Gives an output another mode, as a monitor set to another one: `physical_width` ×
    /// `physical_height` pixels at `scale`. It keeps its top-left corner, on its new pixel grid.
    /// Its seat's outputs whose left edge lies right of its own move along with its right edge,
    /// each kept on its own grid, so that the seat's outputs keep their distances and none comes
    /// to overlap it; another seat's outputs never move
    /// ([ADR-0015](../../../docs/adr/0015-agents-workspaces.md)). Its workspaces and windows,
    /// and those of the outputs that moved, keep their order and their focus and are placed
    /// again: tiled ones in the new working area, fullscreen ones at the output's new size,
    /// floating ones where they were relative to the working area, moved only as far as needed
    /// to stay within reach, as when a workspace moves to another output. A window the change
    /// asks another size counts at that size until its next commit ([`Layout::awaits_commit`]):
    /// the size it committed answered the old one, and placing the strip by it would keep the
    /// view where the old sizes needed it. One whose client never commits again stays at that
    /// size. Refused, changing nothing, for an unknown output, a mode
    /// [`Layout::add_output`] refuses, and a move that would take an output past the
    /// coordinates' range.
    pub fn configure_output(
        &mut self,
        output: OutputId,
        physical_width: u32,
        physical_height: u32,
        scale: f64,
    ) -> Result<(), LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let scale = Scale::new(scale).ok_or(LayoutError::InvalidValue)?;
        let old = self.seats[si].outputs[oi].rect;
        let corner = Point { x: old.x, y: old.y };
        let rect = output_rect(corner, physical_width, physical_height, scale)?;
        let shift = rect.right() - old.right();
        // Every value is checked before anything changes, so that a refusal changes nothing.
        let mut moved = Vec::new();
        if shift.abs() > EPSILON {
            for (index, other) in self.seats[si].outputs.iter().enumerate() {
                if index == oi || other.rect.x <= old.x + EPSILON {
                    continue;
                }
                // Its corner alone is snapped: its size, on its grid already, stays.
                let x = other.scale.snap(other.rect.x + shift);
                if !valid_coordinate(x) {
                    return Err(LayoutError::InvalidValue);
                }
                moved.push((index, Rect { x, ..other.rect }));
            }
        }
        let asked_before = self.asked_on_output(si, oi);
        let seat = &mut self.seats[si];
        seat.outputs[oi].rect = rect;
        seat.outputs[oi].scale = scale;
        for (index, rect) in moved {
            seat.outputs[index].rect = rect;
        }
        for (window, asked) in self.asked_on_output(si, oi) {
            if asked_before.get(&window) != Some(&asked)
                && let Some(record) = self.windows.get_mut(&window)
            {
                record.sizing.committed = None;
            }
        }
        // `tidy` places every workspace of the seat's outputs again in its output's area.
        self.tidy(si);
        Ok(())
    }

    /// Whether `window` is placed at the size it is asked rather than one its client committed:
    /// before its first commit, and after its output's change of mode asked it another size or
    /// [`Layout::set_floating_size`] asked it one, until the next commit given to
    /// [`Layout::commit_size`]. The compositor then gives the commit that answers that size
    /// whatever its size, so that a client that keeps its own is placed by it again. False for a
    /// window the model does not know.
    pub fn awaits_commit(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|record| record.sizing.committed.is_none())
    }

    /// The size each window of output `oi` of seat `si` is asked, on every workspace it holds:
    /// those not shown and the special one over it included.
    fn asked_on_output(&self, si: usize, oi: usize) -> FxHashMap<WindowId, Size> {
        let output = &self.seats[si].outputs[oi];
        let area = output.area(self.options.gap, &self.windows);
        let mut arranged = Vec::new();
        for workspace in output.workspaces.iter().chain(&output.special) {
            workspace.arrange_with_hidden(&area, &mut arranged);
        }
        arranged
            .into_iter()
            .map(|a| (a.window, a.configure))
            .collect()
    }

    /// Makes `output` the seat's active output, where its keys act and its windows open. Refused
    /// for another seat's output.
    pub fn focus_output(&mut self, seat: SeatId, output: OutputId) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let (owner, oi) = self.output_index(output)?;
        if owner != si {
            return Err(LayoutError::OutputOfAnotherSeat);
        }
        self.seats[si].active = oi;
        Ok(())
    }

    // ----- Workspaces -----

    /// Adds a named workspace whose home is `output`, at the end of that output's list. An
    /// output not yet plugged in is accepted: until it comes, the workspace waits on the seat's
    /// active output (niri's way), or with the workspaces without an output. Without `output`,
    /// the workspace goes to the seat's active output and makes it its home. Refused for another
    /// seat's output.
    pub fn add_workspace(
        &mut self,
        seat: SeatId,
        name: &str,
        output: Option<OutputId>,
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if self.named_slot(si, name).is_some() {
            return Err(LayoutError::AlreadyExists);
        }
        let home_index = match output.map(|o| self.output_index(o)) {
            Some(Ok((owner, _))) if owner != si => {
                return Err(LayoutError::OutputOfAnotherSeat);
            }
            Some(Ok((_, oi))) => Some(oi),
            Some(Err(_)) | None => None,
        };
        let tiling = self.options.default_tiling;
        let id = self.ids.new_workspace();
        let seat_ref = &mut self.seats[si];
        let index = home_index.or((!seat_ref.outputs.is_empty()).then_some(seat_ref.active));
        let home = output.or(index.map(|oi| seat_ref.outputs[oi].id));
        let workspace = Workspace::new(id, Some(name.to_owned()), home, tiling);
        match index {
            Some(oi) => seat_ref.outputs[oi].workspaces.push(workspace),
            None => seat_ref.detached.push(workspace),
        }
        self.tidy(si);
        Ok(())
    }

    /// Removes a named workspace: it loses its name and keeps its windows, as in niri; it goes once
    /// it is empty and not shown.
    pub fn remove_workspace(&mut self, seat: SeatId, name: &str) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let slot = self
            .named_slot(si, name)
            .ok_or_else(|| LayoutError::UnknownWorkspace(name.to_owned()))?;
        let (workspace, _) = self.workspace_mut(si, slot);
        workspace.name = None;
        self.tidy(si);
        Ok(())
    }

    /// Shows the workspace named `name` and makes its output the seat's active one; creates it on
    /// the active output if it does not exist.
    pub fn focus_workspace(&mut self, seat: SeatId, name: &str) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let slot = self.named_slot_or_create(si, name);
        self.show_slot(si, slot);
        self.tidy(si);
        Ok(())
    }

    /// Shows the workspace in `slot` and makes its output active; a detached workspace moves to
    /// the active output first, if the seat has one.
    fn show_slot(&mut self, si: usize, slot: Slot) {
        match slot {
            Slot::Output { output, index } => {
                self.show(si, output, index);
                self.seats[si].active = output;
            }
            Slot::Detached(i) => {
                let seat = &mut self.seats[si];
                let active = seat.active;
                if let Some(output) = seat.outputs.get_mut(active) {
                    let mut workspace = seat.detached.remove(i);
                    workspace.settle_on(output.id);
                    output.workspaces.push(workspace);
                    let index = output.workspaces.len() - 1;
                    self.show(si, active, index);
                }
            }
            Slot::ShownSpecial { output } => self.seats[si].active = output,
            Slot::HiddenSpecial(i) => {
                let seat = &mut self.seats[si];
                let active = seat.active;
                if let Some(output) = seat.outputs.get_mut(active) {
                    let special = seat.hidden_specials.remove(i);
                    if let Some(previous) = output.special.replace(special) {
                        seat.hidden_specials.push(previous);
                    }
                }
            }
        }
    }

    /// Shows the previous (`Up`) or next (`Down`) workspace of the seat's active output. Left and
    /// right do nothing: workspaces are stacked vertically.
    pub fn focus_workspace_relative(
        &mut self,
        seat: SeatId,
        direction: Direction,
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if let Some(Slot::Output { output, index }) = self.relative_workspace(si, direction) {
            self.show(si, output, index);
            self.tidy(si);
        }
        Ok(())
    }

    /// The workspace above or below the one the seat's active output shows.
    fn relative_workspace(&self, si: usize, direction: Direction) -> Option<Slot> {
        let seat = &self.seats[si];
        let output = seat.outputs.get(seat.active)?;
        let index = match direction {
            Direction::Up => output.shown.checked_sub(1)?,
            Direction::Down => output.shown + 1,
            Direction::Left | Direction::Right => return None,
        };
        (index < output.workspaces.len()).then_some(Slot::Output {
            output: seat.active,
            index,
        })
    }

    /// Shows the special workspace `name` over the seat's active output, focus in it, created if
    /// it does not exist and taken from another output that shows it; hides it if this output
    /// shows it already.
    pub fn toggle_special(&mut self, seat: SeatId, name: &str) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let tiling = self.options.default_tiling;
        let seat_ref = &mut self.seats[si];
        let active = seat_ref.active;
        if active >= seat_ref.outputs.len() {
            return Err(LayoutError::SeatWithoutOutput);
        }
        if seat_ref.outputs[active]
            .special
            .as_ref()
            .is_some_and(|s| s.name.as_deref() == Some(name))
        {
            let special = seat_ref.outputs[active].special.take();
            seat_ref.hidden_specials.extend(special);
        } else {
            let hidden = seat_ref
                .hidden_specials
                .iter()
                .position(|s| s.name.as_deref() == Some(name))
                .map(|i| seat_ref.hidden_specials.remove(i));
            let shown_elsewhere = || {
                seat_ref.outputs.iter_mut().find_map(|o| {
                    if o.special.as_ref()?.name.as_deref() == Some(name) {
                        o.special.take()
                    } else {
                        None
                    }
                })
            };
            let ids = &mut self.ids;
            let special = hidden.or_else(shown_elsewhere).unwrap_or_else(|| {
                Workspace::new(ids.new_workspace(), Some(name.to_owned()), None, tiling)
            });
            if let Some(previous) = seat_ref.outputs[active].special.replace(special) {
                seat_ref.hidden_specials.push(previous);
            }
        }
        self.tidy(si);
        Ok(())
    }

    /// Changes the tiling of the workspace the seat works in.
    pub fn set_tiling(&mut self, seat: SeatId, tiling: Tiling) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let Some(slot) = self.focused_slot(si) else {
            return Ok(());
        };
        let width = self.options.default_width;
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        workspace.set_tiling(tiling, width, area.as_ref(), ids);
        self.tidy(si);
        Ok(())
    }

    // ----- Focus and moves by a seat -----

    /// Applies `change` to the workspace the seat works in, with the ids to give new columns,
    /// then tidies.
    fn with_focused_workspace(
        &mut self,
        seat: SeatId,
        change: impl FnOnce(&mut Workspace, Option<&Area>, &mut Ids),
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if let Some(slot) = self.focused_slot(si) {
            let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
            change(workspace, area.as_ref(), ids);
            self.tidy(si);
        }
        Ok(())
    }

    /// Moves the seat's focus to the next window in `direction`. In scrolling columns, it stops
    /// at the strip's ends.
    pub fn focus(&mut self, seat: SeatId, direction: Direction) -> Result<(), LayoutError> {
        if cfg!(feature = "parity-canary") {
            crate::parity_canary();
        }
        self.with_focused_workspace(seat, |ws, area, _| ws.focus(direction, area))
    }

    /// Moves the seat's focused column (left, right) or window (up, down) in scrolling columns;
    /// exchanges the focused window with its neighbour in dwindle. Floating windows do not move.
    pub fn move_focused(&mut self, seat: SeatId, direction: Direction) -> Result<(), LayoutError> {
        self.with_focused_workspace(seat, |ws, area, _| ws.move_focused(direction, area))
    }

    /// niri's consume-or-expel, left or right, on the seat's focused window in scrolling columns:
    /// a window sharing its column leaves it, a window alone joins its neighbour's column.
    pub fn consume_or_expel(
        &mut self,
        seat: SeatId,
        direction: Direction,
    ) -> Result<(), LayoutError> {
        self.with_focused_workspace(seat, |ws, area, ids| {
            if let (TilingLayout::Scrolling(s), false) = (&mut ws.tiling, ws.focus_floating) {
                s.consume_or_expel(direction, area, ids);
            }
        })
    }

    /// Switches the seat's focus between the floating and the tiled windows.
    pub fn switch_focus_floating(&mut self, seat: SeatId) -> Result<(), LayoutError> {
        self.with_focused_workspace(seat, |ws, _, _| ws.switch_focus_side())
    }

    /// Moves the seat's focused window to the workspace named `name`, created if it does not
    /// exist; the seat follows it there.
    pub fn move_to_workspace(&mut self, seat: SeatId, name: &str) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let Some((source, window)) = self.focused_with_slot(si) else {
            return Ok(());
        };
        let target = self.named_slot_or_create(si, name);
        if target != source {
            self.move_window(si, source, window, target, true);
        }
        self.tidy(si);
        Ok(())
    }

    /// Moves the seat's focused window to the workspace `output` shows, keeping what a move to a
    /// workspace keeps: floating or tiled, fullscreen, its column's width and full width. As
    /// every move to another workspace, it unpins a pinned window, and moves a dialog alone, its
    /// parent staying where it is. The seat follows it there, `output` becoming its active
    /// output, and a special workspace shown over `output` is hidden, as when the window moves to
    /// a workspace there by name
    /// ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
    /// A window on `output` already, on the workspace it shows or the special one over it,
    /// stays where it is, pinned or not. Nothing happens when the seat focuses no window.
    /// Refused for an unknown output ([`LayoutError::UnknownOutput`]) and another seat's
    /// ([`LayoutError::OutputOfAnotherSeat`]).
    pub fn move_to_output(&mut self, seat: SeatId, output: OutputId) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let (owner, oi) = self.output_index(output)?;
        if owner != si {
            return Err(LayoutError::OutputOfAnotherSeat);
        }
        let Some((source, window)) = self.focused_with_slot(si) else {
            return Ok(());
        };
        if source.output() != Some(oi) {
            let target = Slot::Output {
                output: oi,
                index: self.seats[si].outputs[oi].shown,
            };
            self.move_window(si, source, window, target, true);
        }
        self.tidy(si);
        Ok(())
    }

    /// Moves the seat's focused window to the workspace above (`Up`) or below (`Down`) on its
    /// output; the seat follows it there.
    pub fn move_to_workspace_relative(
        &mut self,
        seat: SeatId,
        direction: Direction,
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let Some((source, window)) = self.focused_with_slot(si) else {
            return Ok(());
        };
        if matches!(source, Slot::Output { .. })
            && let Some(target) = self.relative_workspace(si, direction)
        {
            self.move_window(si, source, window, target, true);
        }
        self.tidy(si);
        Ok(())
    }

    /// Moves the seat's focused window to the special workspace `name`, created if it does not
    /// exist, without following it (Hyprland's way to put a window aside).
    pub fn move_to_special(&mut self, seat: SeatId, name: &str) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        let Some((source, window)) = self.focused_with_slot(si) else {
            return Ok(());
        };
        let tiling = self.options.default_tiling;
        let seat_ref = &self.seats[si];
        let shown = seat_ref
            .outputs
            .iter()
            .position(|o| {
                o.special
                    .as_ref()
                    .is_some_and(|s| s.name.as_deref() == Some(name))
            })
            .map(|output| Slot::ShownSpecial { output });
        let hidden = seat_ref
            .hidden_specials
            .iter()
            .position(|s| s.name.as_deref() == Some(name))
            .map(Slot::HiddenSpecial);
        let target = match shown.or(hidden) {
            Some(target) => target,
            None => {
                let id = self.ids.new_workspace();
                let seat_ref = &mut self.seats[si];
                seat_ref.hidden_specials.push(Workspace::new(
                    id,
                    Some(name.to_owned()),
                    None,
                    tiling,
                ));
                Slot::HiddenSpecial(seat_ref.hidden_specials.len() - 1)
            }
        };
        if target != source {
            self.move_window(si, source, window, target, false);
        }
        self.tidy(si);
        Ok(())
    }

    /// The workspace the seat works in and its focused window.
    fn focused_with_slot(&self, si: usize) -> Option<(Slot, WindowId)> {
        let slot = self.focused_slot(si)?;
        let window = self.workspace(si, slot).focused()?;
        Some((slot, window))
    }

    /// Moves `window` from `source` to `target` in the same seat, keeping it floating or tiled,
    /// fullscreen, and its column's width and full width; a pinned window is unpinned. With
    /// `follow`, the seat shows the target and focuses the window.
    fn move_window(
        &mut self,
        si: usize,
        source: Slot,
        window: WindowId,
        target: Slot,
        follow: bool,
    ) {
        let (from, area) = self.workspace_mut(si, source);
        let fullscreen = from.is_fullscreen(window);
        let column = from.column_width(window);
        let Some(removed) = from.remove(window, area.as_ref()) else {
            return;
        };
        let moving = Moving {
            window,
            floating: removed.map(|(rect, _)| rect),
            fullscreen,
            column,
        };
        self.insert_window(si, target, moving);
        self.close_special_if_emptied(si, source);
        if follow {
            if let Slot::Output { output, .. } = target {
                self.hide_special(si, output);
            }
            self.show_slot(si, target);
            // Showing a detached workspace moves it: find the window again.
            if let Ok((_, slot)) = self.find_window(window) {
                let (workspace, area) = self.workspace_mut(si, slot);
                workspace.focus_window(window, area.as_ref());
            }
        }
    }

    /// Puts a window into the workspace in `slot`, as it was before it moved, and names that
    /// workspace in its record.
    fn insert_window(&mut self, si: usize, slot: Slot, moving: Moving) {
        let options = self.options.clone();
        let home = match slot {
            Slot::Output { output, .. } => Some(self.seats[si].outputs[output].id),
            _ => None,
        };
        // Every move of a window to another workspace a seat asks comes through here: its record
        // follows it, so that `find_window` finds it where it now is.
        let target = self.workspace(si, slot).id;
        if let Some(record) = self.windows.get_mut(&moving.window) {
            record.workspace = target;
        }
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        if let Some(home) = home {
            workspace.settle_on(home);
        }
        match moving.floating {
            Some(rect) => {
                workspace.add_floating(moving.window, Some(rect), rect.size(), area.as_ref(), true);
            }
            None => {
                let (width, full_width) = moving.column.unwrap_or((options.default_width, false));
                workspace.add_tiled(moving.window, width, area.as_ref(), ids);
                if let (true, TilingLayout::Scrolling(s)) = (full_width, &mut workspace.tiling) {
                    s.set_full_width(moving.window, true, area.as_ref());
                }
                if moving.fullscreen {
                    workspace.set_tiled_fullscreen(moving.window, true, area.as_ref(), ids);
                }
            }
        }
    }

    // ----- Windows -----

    /// Opens a window for a seat: on the named workspace of `options`; else a dialog on its
    /// parent's workspace; else on the special workspace shown on the seat's active output, else
    /// on the workspace that output shows. A seat without an output keeps it on a workspace that
    /// waits for one.
    ///
    /// It opens floating when asked to, when it has a parent, when its height is fixed, or, in
    /// dwindle, when its maximum is smaller than the slot it would split (niri and Hyprland,
    /// [ADR-0026](../../../docs/adr/0026-real-clients-in-the-layout.md)). A dialog opens centred
    /// on its parent, kept on the working area, and takes the focus only if its parent has its
    /// seat's focus, a fullscreen parent's included; another window takes it unless a fullscreen
    /// window holds it. Refused for nonsense sizes or limits, and for a parent unknown or on
    /// another seat.
    pub fn open_window(
        &mut self,
        seat: SeatId,
        window: WindowId,
        options: OpenOptions,
    ) -> Result<(), LayoutError> {
        let si = self.seat_index(seat)?;
        if self.windows.contains_key(&window) {
            return Err(LayoutError::AlreadyExists);
        }
        let parent_slot = self.check_opening(si, &options)?;
        let committed = options.committed;
        let focused_before = self.focused(seat);
        let slot = match (&options.workspace, parent_slot) {
            (Some(name), _) => self.named_slot_or_create(si, name),
            (None, Some(slot)) => slot,
            (None, None) => match self.focused_slot(si) {
                Some(slot) => slot,
                None => {
                    let tiling = self.options.default_tiling;
                    let seat_ref = &mut self.seats[si];
                    if seat_ref.detached.is_empty() {
                        let id = self.ids.new_workspace();
                        seat_ref
                            .detached
                            .push(Workspace::new(id, None, None, tiling));
                    }
                    Slot::Detached(0)
                }
            },
        };
        // Its rule's size counts once it is known to float, below.
        let sizing = opening_sizing(&options);
        // Recorded before it enters its workspace, below: the workspace's area reads its sizing.
        self.windows.insert(
            window,
            WindowRecord {
                seat,
                workspace: self.workspace(si, slot).id,
                parent: options.parent,
                sizing,
                fake_fullscreen: false,
                floating_rect: None,
                float_after_fullscreen: false,
                minimised: false,
            },
        );
        let home = match slot {
            Slot::Output { output, .. } => Some(self.seats[si].outputs[output].id),
            _ => None,
        };
        let default_width = self.options.default_width;
        let size = options
            .size
            .or(committed)
            .or(sizing.fixed_size())
            .unwrap_or(self.options.default_floating_size);
        // niri: a dialog takes the focus only from its parent (src/layout/workspace.rs:681).
        let takes_focus = options.parent.is_none_or(|p| focused_before == Some(p));
        let parent_here = options
            .parent
            .filter(|&p| self.workspace(si, slot).contains(p));
        let (floats, fullscreen) = {
            let area = self.slot_area(si, slot);
            opening_shape(self.workspace(si, slot), &options, &sizing, area.as_ref())
        };
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        if let Some(home) = home {
            workspace.settle_on(home);
        }
        // As niri: a window opened floating and fullscreen floats on leaving fullscreen, centred
        // at its size.
        let float_after = floats && fullscreen;
        let floating_rect = area.as_ref().filter(|_| float_after).map(|area| {
            let x = ((area.working.w - size.w) / 2.0).max(0.0);
            let y = ((area.working.h - size.h) / 2.0).max(0.0);
            Rect::new(x, y, size.w, size.h)
        });
        if floats && !fullscreen {
            let rect = parent_here
                .zip(area.as_ref())
                .and_then(|(parent, area)| rect_over_parent(workspace, parent, size, area));
            workspace.add_floating(window, rect, size, area.as_ref(), takes_focus);
            if takes_focus && parent_here.is_some() {
                // Over a fullscreen parent too: its own dialog takes the focus and shows over it,
                // the parent staying fullscreen (games first, ADR-0026).
                workspace.focus_window(window, area.as_ref());
            }
        } else {
            let width = options.width.unwrap_or(default_width);
            workspace.add_tiled(window, width, area.as_ref(), ids);
            if fullscreen {
                workspace.set_tiled_fullscreen(window, true, area.as_ref(), ids);
            }
        }
        if let Some(record) = self.windows.get_mut(&window) {
            record.float_after_fullscreen = float_after;
            record.floating_rect = floating_rect;
            // A rule's size is a floating size: a window opening tiled keeps following commits
            // when it floats later.
            record.sizing.floating_size_set = options.size.is_some() && floats;
        }
        self.tidy(si);
        Ok(())
    }

    /// The size a window would be asked in its first configure if it opened now with `options`,
    /// so that its client draws its first frame at the size it will have (ADR-0026). Nothing
    /// changes: it reads where [`Layout::open_window`] would put the window, decides as it does
    /// whether the window floats or is fullscreen, and is refused for the same reasons. 0 on each
    /// axis a floating window chooses itself, and 0 × 0 on a seat without an output, to let the
    /// client choose.
    ///
    /// Its cost does not grow with the seat's windows, but in dwindle, as opening the window does:
    /// it scans the workspace's tree for the leaf the window splits, then walks that leaf's depth.
    /// A dialog's parent is found from its record, among the seat's workspaces, not their windows.
    pub fn size_on_open(&self, seat: SeatId, options: &OpenOptions) -> Result<Size, LayoutError> {
        let si = self.seat_index(seat)?;
        let parent_slot = self.check_opening(si, options)?;
        let seat = &self.seats[si];
        // A named workspace that does not exist yet would be made, empty, on the active output:
        // read as one, under an id never given, since ids start at 1.
        let new_workspace;
        let (workspace, output) = match (&options.workspace, parent_slot) {
            (Some(name), _) => match self.named_slot(si, name) {
                Some(slot) => (self.workspace(si, slot), slot.output()),
                None => {
                    new_workspace = Workspace::new(
                        WorkspaceId(0),
                        Some(name.clone()),
                        None,
                        self.options.default_tiling,
                    );
                    (&new_workspace, Some(seat.active))
                }
            },
            (None, Some(slot)) => (self.workspace(si, slot), slot.output()),
            // Without an output, the seat has no area to read a size from.
            (None, None) => match self.focused_slot(si) {
                Some(slot) => (self.workspace(si, slot), slot.output()),
                None => return Ok(Size::default()),
            },
        };
        let area_of = |output: usize| {
            seat.outputs
                .get(output)
                .map(|o| o.area(self.options.gap, &self.windows))
        };
        // Placed on its workspace's output, if it has one; asked from it, else from the seat's
        // active output.
        let placed = output.and_then(area_of);
        let Some(asked) = area_of(output.unwrap_or(seat.active)) else {
            return Ok(Size::default());
        };
        Ok(self.opening_size(workspace, options, placed.as_ref(), &asked))
    }

    /// The size a window opening on `workspace` with `options` is asked once open: placed on
    /// `placed`, its workspace's output's area, none for a workspace without an output; asked
    /// from `asked`, that output's area, or the seat's active output's.
    fn opening_size(
        &self,
        workspace: &Workspace,
        options: &OpenOptions,
        placed: Option<&Area>,
        asked: &Area,
    ) -> Size {
        let sizing = opening_sizing(options);
        let (floats, fullscreen) = opening_shape(workspace, options, &sizing, placed);
        if fullscreen {
            return whole_size(asked.output.size());
        }
        if floats {
            // A rule's size is asked and kept; without one, a floating window chooses its own,
            // but on a fixed axis (`Floating::arrange`).
            return match options.size {
                Some(size) => whole_size(Floating::opened_size(size, placed)),
                None => sizing.fixed_axes(),
            };
        }
        match &workspace.tiling {
            TilingLayout::Scrolling(_) => Scrolling::opening_size(
                options.width.unwrap_or(self.options.default_width),
                sizing,
                asked,
            ),
            TilingLayout::Dwindle(dwindle) => whole_size(dwindle.new_window_slot(asked).size()),
        }
    }

    /// What [`Layout::open_window`] refuses in `options` for seat `si`, before anything changes,
    /// the window's id aside: a nonsense size, width, limit or committed size, and a parent that
    /// is unknown or on another seat. Returns where the parent is.
    fn check_opening(&self, si: usize, options: &OpenOptions) -> Result<Option<Slot>, LayoutError> {
        if let Some(size) = options.size
            && !valid_size(size)
        {
            return Err(LayoutError::InvalidValue);
        }
        if let Some(width) = options.width
            && !valid_width(width)
        {
            return Err(LayoutError::InvalidValue);
        }
        if !valid_limits(options.min_size, options.max_size) {
            return Err(LayoutError::InvalidValue);
        }
        if let Some(size) = options.committed
            && !valid_size(size)
        {
            return Err(LayoutError::InvalidValue);
        }
        match options.parent {
            Some(parent) => match self.find_window(parent) {
                Ok((parent_seat, slot)) if parent_seat == si => Ok(Some(slot)),
                _ => Err(LayoutError::UnknownWindow(parent)),
            },
            None => Ok(None),
        }
    }

    /// The area of the workspace in `slot`, when it is on an output.
    fn slot_area(&self, si: usize, slot: Slot) -> Option<Area<'_>> {
        let output = &self.seats[si].outputs[slot.output()?];
        Some(output.area(self.options.gap, &self.windows))
    }

    /// The size `window` is asked, drawn or hidden: from its workspace's output, or the seat's
    /// active output for a workspace without one. None on a seat without an output. What
    /// [`Layout::size_on_open`] foretells, read once the window is open.
    #[cfg(test)]
    fn asked_size(&self, window: WindowId) -> Option<Size> {
        let (si, slot) = self.find_window(window).ok()?;
        let seat = &self.seats[si];
        let area = seat
            .outputs
            .get(slot.output().unwrap_or(seat.active))?
            .area(self.options.gap, &self.windows);
        let mut placed = Vec::new();
        self.workspace(si, slot)
            .arrange_with_hidden(&area, &mut placed);
        placed
            .into_iter()
            .find(|p| p.window == window)
            .map(|p| p.configure)
    }

    /// Closes a window: it leaves the model. A fullscreen window's dialog closing with the focus
    /// gives the focus back to it (games first, ADR-0026). Its own dialogs become its parent's, as
    /// xdg-shell says.
    pub fn close_window(&mut self, window: WindowId) -> Result<(), LayoutError> {
        let (si, slot) = self.find_window(window)?;
        let parent = self.windows.get(&window).and_then(|r| r.parent);
        let workspace = self.workspace(si, slot);
        let back_to =
            parent.filter(|&p| workspace.focused() == Some(window) && workspace.is_fullscreen(p));
        let (workspace, area) = self.workspace_mut(si, slot);
        if !workspace.forget_minimised(window) {
            workspace.remove(window, area.as_ref());
        }
        if let Some(parent) = back_to {
            workspace.focus_window(parent, area.as_ref());
        }
        self.windows.remove(&window);
        for record in self.windows.values_mut() {
            if record.parent == Some(window) {
                record.parent = parent;
            }
        }
        self.close_special_if_emptied(si, slot);
        self.tidy(si);
        Ok(())
    }

    /// Gives a window its seat's focus, showing its workspace and making its output active. A
    /// hidden special workspace is shown on the seat's active output; a special workspace shown
    /// over the window's own is hidden. A minimised window comes back to its place first
    /// ([`Layout::minimise`]). Refused for a window on a workspace without an output, which stays
    /// minimised if it was.
    pub fn focus_window(&mut self, window: WindowId) -> Result<(), LayoutError> {
        let (si, slot) = self.find_window(window)?;
        if matches!(slot, Slot::Detached(_)) || self.seats[si].outputs.is_empty() {
            return Err(LayoutError::WorkspaceWithoutOutput);
        }
        if let Slot::Output { output, .. } = slot {
            self.hide_special(si, output);
        }
        self.show_slot(si, slot);
        let (_, slot) = self.find_window(window)?;
        let width = self.options.default_width;
        let follows_commit = self
            .windows
            .get(&window)
            .filter(|record| !record.sizing.floating_size_set)
            .and_then(|record| record.sizing.committed);
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        let restored = workspace.restore(window, width, area.as_ref(), ids);
        if restored && let Some(size) = follows_commit {
            // Its commits while minimised moved no rectangle: a floating one takes the last.
            workspace
                .floating
                .follow_commit(window, size, area.as_ref());
        }
        workspace.focus_window(window, area.as_ref());
        if let (true, Some(record)) = (restored, self.windows.get_mut(&window)) {
            record.minimised = false;
        }
        self.tidy(si);
        Ok(())
    }

    /// Minimises a window
    /// ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)):
    /// it leaves the layout, as it would close, and is drawn nowhere, but its workspace keeps it
    /// with its place, which [`Layout::focus_window`] puts it back in. The focus goes to its
    /// neighbour; a fullscreen window's dialog minimised with the focus gives the focus back to
    /// it, as when it closes; a special workspace it leaves with no window shown is hidden. Its
    /// dialogs stay where they are. Nothing happens to a window already minimised.
    pub fn minimise(&mut self, window: WindowId) -> Result<(), LayoutError> {
        let (si, slot) = self.find_window(window)?;
        if self.is_minimised(window) {
            return Ok(());
        }
        let parent = self.windows.get(&window).and_then(|r| r.parent);
        let workspace = self.workspace(si, slot);
        let back_to =
            parent.filter(|&p| workspace.focused() == Some(window) && workspace.is_fullscreen(p));
        let (workspace, area) = self.workspace_mut(si, slot);
        workspace.minimise(window, area.as_ref());
        if let Some(parent) = back_to {
            workspace.focus_window(parent, area.as_ref());
        }
        if let Some(record) = self.windows.get_mut(&window) {
            record.minimised = true;
        }
        self.close_special_if_emptied(si, slot);
        self.tidy(si);
        Ok(())
    }

    /// Whether `window` is minimised; false for an unknown window. Its cost is a lookup of its
    /// record, whatever the windows.
    pub fn is_minimised(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|record| record.minimised)
    }

    /// [`Layout::find_window`] for an operation that moves or reshapes a window in its layout:
    /// refused for a minimised one, which [`Layout::focus_window`] brings back first.
    fn find_placed_window(&self, window: WindowId) -> Result<(usize, Slot), LayoutError> {
        let found = self.find_window(window)?;
        if self.is_minimised(window) {
            return Err(LayoutError::WindowMinimised);
        }
        Ok(found)
    }

    /// Floats a tiled window, at the rectangle it last floated at or centred at its tiled size;
    /// or tiles a floating window, where a new window would go. A fullscreen window leaves
    /// fullscreen first; a pinned one is unpinned. A tiled window is asked its tile's size: a
    /// floating size asked and not yet answered ([`Layout::set_floating_size`]) is asked no more.
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_floating(&mut self, window: WindowId, floating: bool) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        let default_width = self.options.default_width;
        let default_size = self.options.default_floating_size;
        let saved_rect = self.windows.get(&window).and_then(|r| r.floating_rect);
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        let is_tiled = workspace.is_tiled(window);
        let mut new_rect = None;
        if floating && is_tiled {
            // Out of fullscreen first, so that its tiled size, not the output's, is measured.
            workspace.set_tiled_fullscreen(window, false, area.as_ref(), ids);
            let size = area
                .as_ref()
                .and_then(|area| drawn_rect(workspace, window, area))
                .map_or(default_size, |r| r.size());
            let was_focused = workspace.focused() == Some(window);
            workspace.remove(window, area.as_ref());
            workspace.add_floating(window, saved_rect, size, area.as_ref(), was_focused);
        } else if !floating && !is_tiled {
            let was_focused = workspace.focused() == Some(window);
            if let Some(Some((rect, _))) = workspace.remove(window, area.as_ref()) {
                new_rect = Some(rect);
            }
            workspace.add_tiled(window, default_width, area.as_ref(), ids);
            if was_focused {
                workspace.focus_window(window, area.as_ref());
            }
        }
        if let (Some(rect), Some(record)) = (new_rect, self.windows.get_mut(&window)) {
            record.floating_rect = Some(rect);
            record.float_after_fullscreen = false;
            record.sizing.floating_size_asked = None;
        }
        self.tidy(si);
        Ok(())
    }

    /// Moves and resizes a floating window; `rect` is relative to the working area's top-left
    /// corner; enough of the window stays on it to grab it. A new size is asked of its client and
    /// kept from then on, rather than following its commits; a move alone keeps it following
    /// them. Refused for a tiled window.
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_floating_rect(&mut self, window: WindowId, rect: Rect) -> Result<(), LayoutError> {
        if !(valid_coordinate(rect.x) && valid_coordinate(rect.y) && valid_size(rect.size())) {
            return Err(LayoutError::InvalidValue);
        }
        let (si, slot) = self.find_placed_window(window)?;
        let (workspace, area) = self.workspace_mut(si, slot);
        let Some(before) = workspace.floating.rect(window) else {
            return Err(LayoutError::WindowTiled);
        };
        workspace.floating.set_rect(window, rect, area.as_ref());
        // Compared once fitted, so that a move alone never counts as a resize.
        let after = workspace.floating.rect(window).unwrap_or(before);
        let resized = after.size() != before.size();
        if let (true, Some(record)) = (resized, self.windows.get_mut(&window)) {
            record.sizing.floating_size_set = true;
        }
        self.tidy(si);
        Ok(())
    }

    /// Asks a floating window's client for `size`, in logical units, once, its top-left corner
    /// kept: the size a command gives it
    /// ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md)).
    /// The size is kept within the minimum and maximum its client set, on each axis where it set
    /// one: a window of a fixed size is asked that size. It may be larger than its output, up to
    /// [`MAX_SIZE`]; its corner moves only when the window would no longer keep enough of itself
    /// on the working area to grab it, as [`Layout::set_floating_rect`] keeps it.
    ///
    /// Unlike that resize, the size is not kept: the window follows its client's commits all
    /// along, as a floating window that chooses its own size does
    /// ([ADR-0169](../../../docs/adr/0169-floating-an-agents-seat-whose-windows-float-at-their-own-size.md)).
    /// A window that a rule's size or an earlier resize held at a size is freed from it for good:
    /// from this ask on, it follows its client's commits, until a resize holds it again.
    ///
    /// How the size reaches one configure, and how following resumes:
    ///
    /// 1. From now until the next commit given to [`Layout::commit_size`], [`Layout::arrange`]
    ///    gives the window the size, in whole units, as the size it is asked
    ///    ([`Placed::configure`]), in place of 0 on each axis not fixed, or of a rule's size. The
    ///    compositor owes the window a configure for each ask that succeeds, sent at the next
    ///    arrangement even when the window was asked that size already, so that its client has a
    ///    configure to answer.
    /// 2. Meanwhile the window awaits a commit ([`Layout::awaits_commit`]): it is placed at the
    ///    size asked, and the compositor gives the layout the commit that answers that configure
    ///    whatever its size, so that a client that keeps its own size ends the ask too.
    /// 3. That commit ends the ask: the window takes the size committed, keeping its corner, and
    ///    is asked 0 × 0 again, or its fixed size. The compositor's next configure, sent when the
    ///    size asked changed back, lets its client choose its size, and every later commit moves
    ///    the window's size, as before the ask. A commit of another size given before the
    ///    configure went out ends the ask too, and the size then reaches no configure: the
    ///    client chose its own meanwhile, and its choice stands.
    ///
    /// Tiling the window, or making it fullscreen, before it answers ends the ask, unanswered:
    /// it is asked its tiled size instead.
    ///
    /// Refused for a size zero, negative, not finite or above [`MAX_SIZE`]
    /// ([`LayoutError::InvalidValue`]), a tiled window, a fullscreen one included
    /// ([`LayoutError::WindowTiled`]), and a minimised one ([`LayoutError::WindowMinimised`]).
    pub fn set_floating_size(&mut self, window: WindowId, size: Size) -> Result<(), LayoutError> {
        if !valid_size(size) {
            return Err(LayoutError::InvalidValue);
        }
        let (si, slot) = self.find_placed_window(window)?;
        let size = self
            .windows
            .get(&window)
            .map_or(size, |record| record.sizing.within_limits(size));
        let (workspace, area) = self.workspace_mut(si, slot);
        let Some(rect) = workspace.floating.rect(window) else {
            return Err(LayoutError::WindowTiled);
        };
        let resized = Rect::new(rect.x, rect.y, size.w, size.h);
        workspace.floating.set_rect(window, resized, area.as_ref());
        if let Some(record) = self.windows.get_mut(&window) {
            record.sizing.floating_size_set = false;
            record.sizing.floating_size_asked = Some(size);
            record.sizing.committed = None;
        }
        self.tidy(si);
        Ok(())
    }

    /// Records the minimum and maximum sizes a window's client asks, 0 on an axis for none.
    /// Refused for a value not finite, negative or above 100,000, and for a maximum below the
    /// minimum on the same axis.
    pub fn set_size_limits(
        &mut self,
        window: WindowId,
        min: Size,
        max: Size,
    ) -> Result<(), LayoutError> {
        if !valid_limits(min, max) {
            return Err(LayoutError::InvalidValue);
        }
        let (si, slot) = self.find_window(window)?;
        let held = self.view_from_focused(si, slot);
        if let Some(record) = self.windows.get_mut(&window) {
            record.sizing.min = min;
            record.sizing.max = max;
        }
        self.set_view_from_focused(si, slot, held);
        self.tidy(si);
        Ok(())
    }

    /// Records the window geometry a window's client committed. Scrolling columns follow it, the
    /// focused column staying where it is on screen; a dwindle window is drawn at it inside its
    /// slot, a fullscreen one centred on its output; and a floating one takes it, keeping its
    /// top-left corner, unless a rule or the compositor set its size (ADR-0026). It ends the ask
    /// of a floating size asked once ([`Layout::set_floating_size`]). Refused for a size zero,
    /// negative, not finite or above 100,000.
    pub fn commit_size(&mut self, window: WindowId, size: Size) -> Result<(), LayoutError> {
        if !valid_size(size) {
            return Err(LayoutError::InvalidValue);
        }
        let (si, slot) = self.find_window(window)?;
        let held = self.view_from_focused(si, slot);
        let mut follows = false;
        if let Some(record) = self.windows.get_mut(&window) {
            record.sizing.committed = Some(size);
            // The commit that answers a size asked once, or any later one, ends the ask.
            record.sizing.floating_size_asked = None;
            follows = !record.sizing.floating_size_set;
        }
        if follows {
            let (workspace, area) = self.workspace_mut(si, slot);
            workspace
                .floating
                .follow_commit(window, size, area.as_ref());
        }
        self.set_view_from_focused(si, slot, held);
        self.tidy(si);
        Ok(())
    }

    /// Where the view of the workspace in `slot` is from its focused column, when the workspace
    /// is on an output and has scrolling columns. Read before a window's sizes change and given
    /// back after, it keeps the focused column where it is on screen while a column on its left
    /// changes width, as niri does (src/layout/scrolling.rs:1308-1343).
    fn view_from_focused(&self, si: usize, slot: Slot) -> Option<f64> {
        let output = match slot {
            Slot::Output { output, .. } | Slot::ShownSpecial { output } => output,
            Slot::Detached(_) | Slot::HiddenSpecial(_) => return None,
        };
        let area = self.seats[si].outputs[output].area(self.options.gap, &self.windows);
        self.workspace(si, slot).view_from_focused(&area)
    }

    /// Gives back a view read by [`Layout::view_from_focused`].
    fn set_view_from_focused(&mut self, si: usize, slot: Slot, held: Option<f64>) {
        let (workspace, area) = self.workspace_mut(si, slot);
        if let (Some(held), Some(area)) = (held, area) {
            workspace.set_view_from_focused(held, &area);
        }
    }

    /// A client's request to activate its window (xdg-activation): focuses it, as
    /// [`Layout::focus_window`], and returns true; unless a fullscreen window holds the seat's
    /// focus and the window is neither it nor its dialog: then returns false and changes
    /// nothing, and the compositor marks the window urgent (games first, ADR-0026).
    pub fn request_activation(&mut self, window: WindowId) -> Result<bool, LayoutError> {
        let (si, _) = self.find_window(window)?;
        // A game holds its screen while it, its dialog or a window over it has the focus.
        if let Some(slot) = self.focused_slot(si)
            && let Some(game) = self.workspace(si, slot).shown_fullscreen()
            && !self.is_dialog_of(window, game)
            && self.workspace(si, slot).focused() != Some(window)
        {
            return Ok(false);
        }
        self.focus_window(window)?;
        Ok(true)
    }

    /// Whether `window` is `ancestor` or a dialog of it, directly or through other dialogs: a
    /// game's settings dialog may open a file chooser of its own. The walk is bounded by the
    /// number of windows, so a cycle of parents could not loop.
    fn is_dialog_of(&self, window: WindowId, ancestor: WindowId) -> bool {
        let mut current = Some(window);
        for _ in 0..=self.windows.len() {
            match current {
                Some(w) if w == ancestor => return true,
                Some(w) => current = self.windows.get(&w).and_then(|r| r.parent),
                None => return false,
            }
        }
        false
    }

    /// Makes a window fullscreen, or not. A fullscreen window is always tiled, as in niri: a
    /// floating one moves into the tiled layout, and floats again where it was when it leaves
    /// fullscreen; a floating size asked and not yet answered ([`Layout::set_floating_size`]) is
    /// asked no more. Either way the window stops being fake fullscreen: the two states exclude
    /// each other, and a client asking to leave fullscreen leaves both (niri). Refused for a pinned
    /// window, as in Hyprland: unpin it first; and in dwindle while another window's fullscreen
    /// holds the focus, so that no client takes a game's screen (the owner's choice, ADR-0019).
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_fullscreen(
        &mut self,
        window: WindowId,
        fullscreen: bool,
    ) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        if fullscreen && self.workspace(si, slot).floating.is_pinned(window) {
            return Err(LayoutError::PinnedNotFullscreen);
        }
        if fullscreen && screen_held_by_another(self.workspace(si, slot), window) {
            return Err(LayoutError::ScreenHeld);
        }
        let default_width = self.options.default_width;
        let record = self.windows.get(&window).cloned();
        let (workspace, area, ids) = self.workspace_and_ids_mut(si, slot);
        let mut float_after = record.as_ref().is_some_and(|r| r.float_after_fullscreen);
        let mut saved_rect = record.as_ref().and_then(|r| r.floating_rect);
        if fullscreen {
            if !workspace.is_fullscreen(window) {
                // As niri: whether it floats back is decided at each entry into fullscreen.
                float_after = !workspace.is_tiled(window);
            }
            if !workspace.is_tiled(window) {
                if let Some(Some((rect, _))) = workspace.remove(window, area.as_ref()) {
                    saved_rect = Some(rect);
                }
                workspace.add_tiled(window, default_width, area.as_ref(), ids);
            }
            workspace.set_tiled_fullscreen(window, true, area.as_ref(), ids);
        } else if workspace.is_fullscreen(window) {
            workspace.set_tiled_fullscreen(window, false, area.as_ref(), ids);
            if float_after {
                let was_focused = workspace.focused() == Some(window);
                workspace.remove(window, area.as_ref());
                let size = saved_rect.map_or(self.options.default_floating_size, |r| r.size());
                let (workspace, area) = self.workspace_mut(si, slot);
                workspace.add_floating(window, saved_rect, size, area.as_ref(), was_focused);
                float_after = false;
            }
        }
        if let Some(record) = self.windows.get_mut(&window) {
            record.float_after_fullscreen = float_after;
            record.floating_rect = saved_rect;
            record.fake_fullscreen = false;
            if fullscreen {
                // Tiled now, it is asked the output's size, not a floating size it never answered.
                record.sizing.floating_size_asked = None;
            }
        }
        self.tidy(si);
        Ok(())
    }

    /// Tells a window it is fullscreen, or not, without changing its place (fake fullscreen). A
    /// really fullscreen window leaves fullscreen first (niri).
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_fake_fullscreen(&mut self, window: WindowId, fake: bool) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        if fake && self.workspace(si, slot).is_fullscreen(window) {
            self.set_fullscreen(window, false)?;
        }
        if let Some(record) = self.windows.get_mut(&window) {
            record.fake_fullscreen = fake;
        }
        Ok(())
    }

    /// Makes a tiled window's column full width (scrolling), or maximises it over the working
    /// area (dwindle), or neither. Nothing happens to a floating window. Maximising is refused in
    /// dwindle while another window's fullscreen holds the focus (ADR-0019).
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_full_width(
        &mut self,
        window: WindowId,
        full_width: bool,
    ) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        if full_width && screen_held_by_another(self.workspace(si, slot), window) {
            return Err(LayoutError::ScreenHeld);
        }
        let (workspace, area) = self.workspace_mut(si, slot);
        match &mut workspace.tiling {
            TilingLayout::Scrolling(s) => {
                s.set_full_width(window, full_width, area.as_ref());
            }
            TilingLayout::Dwindle(d) => {
                d.set_maximized(window, full_width);
            }
        }
        if workspace.is_tiled(window) && workspace.focused_tiled() == Some(window) {
            workspace.focus_floating = false;
        }
        self.tidy(si);
        Ok(())
    }

    /// Sets a tiled window's column to the next preset width (`forward`) or the previous one.
    /// Only scrolling columns on an output have widths; elsewhere nothing happens.
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn cycle_preset_width(
        &mut self,
        window: WindowId,
        forward: bool,
    ) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        let presets = self.options.preset_widths.clone();
        let (workspace, area) = self.workspace_mut(si, slot);
        if let (TilingLayout::Scrolling(s), Some(area)) = (&mut workspace.tiling, area) {
            s.cycle_preset_width(window, &presets, forward, &area);
        }
        self.tidy(si);
        Ok(())
    }

    /// Widens a tiled window's column by `delta`, a share of the working area; negative narrows.
    /// Only scrolling columns on an output have widths; elsewhere nothing happens.
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn change_width(&mut self, window: WindowId, delta: f64) -> Result<(), LayoutError> {
        if !delta.is_finite() {
            return Err(LayoutError::InvalidValue);
        }
        let (si, slot) = self.find_placed_window(window)?;
        let (workspace, area) = self.workspace_mut(si, slot);
        if let (TilingLayout::Scrolling(s), Some(area)) = (&mut workspace.tiling, area) {
            s.change_width(window, delta, &area);
        }
        self.tidy(si);
        Ok(())
    }

    /// Pins a floating window over every workspace of its output, or unpins it. Refused, as in
    /// Hyprland, for a tiled window (fullscreen ones included), and for a window that is not on the
    /// workspace its output shows (a special one, a hidden one).
    /// Refused for a minimised window ([`LayoutError::WindowMinimised`]).
    pub fn set_pinned(&mut self, window: WindowId, pinned: bool) -> Result<(), LayoutError> {
        let (si, slot) = self.find_placed_window(window)?;
        let Slot::Output { output, index } = slot else {
            return Err(LayoutError::PinnedOutsideShownWorkspace);
        };
        if self.seats[si].outputs[output].shown != index {
            return Err(LayoutError::PinnedOutsideShownWorkspace);
        }
        let (workspace, _) = self.workspace_mut(si, slot);
        if !workspace.floating.set_pinned(window, pinned) {
            return Err(LayoutError::PinnedNotFloating);
        }
        self.tidy(si);
        Ok(())
    }

    // ----- Reading the model -----

    /// The window a seat focuses: on its active output, in the special workspace shown there or
    /// in the workspace it shows.
    pub fn focused(&self, seat: SeatId) -> Option<WindowId> {
        let si = self.seat_index(seat).ok()?;
        self.focused_with_slot(si).map(|(_, window)| window)
    }

    /// The seat's active output.
    pub fn active_output(&self, seat: SeatId) -> Option<OutputId> {
        let seat = &self.seats[self.seat_index(seat).ok()?];
        seat.outputs.get(seat.active).map(|o| o.id)
    }

    /// A seat's outputs, in the order they were added.
    pub fn outputs(&self, seat: SeatId) -> Result<Vec<OutputId>, LayoutError> {
        let si = self.seat_index(seat)?;
        Ok(self.seats[si].outputs.iter().map(|o| o.id).collect())
    }

    /// Every seat, in the order they were added.
    pub fn seats(&self) -> Vec<SeatId> {
        self.seats.iter().map(|s| s.id).collect()
    }

    /// The output's scale: physical pixels per logical unit.
    pub fn output_scale(&self, output: OutputId) -> Result<Scale, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        Ok(self.seats[si].outputs[oi].scale)
    }

    /// The output's rectangle, in logical coordinates.
    pub fn output_rect(&self, output: OutputId) -> Result<Rect, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        Ok(self.seats[si].outputs[oi].rect)
    }

    /// The windows an output shows, in drawing order, bottom to top: the workspace it shows, its
    /// tiled windows then its floating ones; the special workspace over it; the pinned windows
    /// over everything, as in Hyprland. While a fullscreen window holds a workspace's focus, its
    /// floating and pinned windows are not drawn. Each comes with the rectangle it is drawn in,
    /// the size its client is asked, and its workspace, layer and column ([`Placed`]);
    /// [`Layout::shown_workspaces`] gives the camera its strip is seen through.
    ///
    /// Its cost is linear in the windows of the workspaces shown, save a scrolling column whose
    /// windows' minimum heights do not fit: that column costs up to the square of its windows.
    pub fn arrange(&self, output: OutputId) -> Result<Vec<Placed>, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let o = &self.seats[si].outputs[oi];
        let focused = self.focused(self.seats[si].id);
        let area = o.area(self.options.gap, &self.windows);
        let shown = &o.workspaces[o.shown];
        // Sized once for every window of the model, so that neither list grows on the way.
        let mut raw = Vec::with_capacity(self.windows.len());
        shown.arrange(&area, &mut raw);
        let mut placed: Vec<Placed> = Vec::with_capacity(self.windows.len());
        let mut pinned = Vec::new();
        for a in raw.drain(..) {
            if a.layer == Layer::Pinned {
                pinned.push(a);
            } else {
                placed.push(self.placed(focused, shown.id, a));
            }
        }
        let mut special_covers = false;
        if let Some(special) = &o.special {
            special.arrange(&area, &mut raw);
            placed.extend(raw.drain(..).map(|a| self.placed(focused, special.id, a)));
            special_covers = special.fullscreen_covers();
        }
        // A fullscreen window of the special workspace hides them too: nothing over a game.
        if !special_covers {
            placed.extend(
                pinned
                    .into_iter()
                    .map(|a| self.placed(focused, shown.id, a)),
            );
        }
        Ok(placed)
    }

    /// The workspaces an output shows, each with its camera and the working area it is arranged
    /// in ([`WorkspaceView`](crate::WorkspaceView)): what following its windows from one
    /// arrangement to the next needs. Refused for an unknown output.
    pub fn shown_workspaces(&self, output: OutputId) -> Result<ShownWorkspaces, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let o = &self.seats[si].outputs[oi];
        let area = o.area(self.options.gap, &self.windows);
        Ok(ShownWorkspaces {
            main: o.workspaces[o.shown].view(&area),
            special: o.special.as_ref().map(|special| special.view(&area)),
        })
    }

    /// The windows of `workspace`, one of an output's workspaces as [`Layout::workspaces`] lists
    /// them, shown or not, arranged as that output would show it alone: its tiled windows, then
    /// its floating ones, then its pinned ones, without the special workspace over the output.
    /// What the owner's peek at a workspace not shown draws, in a thumbnail or an overview
    /// ([ADR-0015](../../../docs/adr/0015-agents-workspaces.md)); it changes nothing, and no
    /// client is asked a new size. A seat's workspaces are read whatever the seat: a peek only
    /// reads. Refused for an unknown output, and for a workspace that is not one of its own,
    /// the special workspace shown over it included.
    ///
    /// Its cost is that of [`Layout::arrange`] for that workspace alone.
    pub fn arrange_workspace(
        &self,
        output: OutputId,
        workspace: WorkspaceId,
    ) -> Result<Vec<Placed>, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let o = &self.seats[si].outputs[oi];
        let workspace = o
            .workspaces
            .iter()
            .find(|w| w.id == workspace)
            .ok_or(LayoutError::InvalidValue)?;
        let focused = self.focused(self.seats[si].id);
        let area = o.area(self.options.gap, &self.windows);
        let mut raw = Vec::new();
        workspace.arrange(&area, &mut raw);
        let (pinned, unpinned): (Vec<_>, Vec<_>) =
            raw.into_iter().partition(|a| a.layer == Layer::Pinned);
        Ok(unpinned
            .into_iter()
            .chain(pinned)
            .map(|a| self.placed(focused, workspace.id, a))
            .collect())
    }

    /// A window as arranged on `workspace`, with what the model knows of its state; `focused` is
    /// its seat's focused window.
    fn placed(&self, focused: Option<WindowId>, workspace: WorkspaceId, a: Arranged) -> Placed {
        Placed {
            window: a.window,
            rect: a.rect,
            configure: a.configure,
            tiled: matches!(a.layer, Layer::Strip | Layer::Tiles),
            fullscreen: a.fullscreen
                || self
                    .windows
                    .get(&a.window)
                    .is_some_and(|r| r.fake_fullscreen),
            activated: focused == Some(a.window),
            workspace,
            layer: a.layer,
            column: a.column,
        }
    }

    /// The seat whose workspaces hold `window`; none for a window the model does not hold. It
    /// reads the window's record alone, whatever the number of windows.
    pub fn seat_of_window(&self, window: WindowId) -> Option<SeatId> {
        self.windows.get(&window).map(|record| record.seat)
    }

    /// The seat `output` belongs to; none for an output the model does not hold.
    pub fn seat_of_output(&self, output: OutputId) -> Option<SeatId> {
        self.output_index(output)
            .ok()
            .map(|(si, _)| self.seats[si].id)
    }

    /// Where a window is, without its state: found from the window's record, whether it is
    /// minimised included, at a cost that grows with its seat's workspaces, never with their
    /// windows.
    pub fn window_place(&self, window: WindowId) -> Option<WindowPlace> {
        let (si, slot) = self.find_window(window).ok()?;
        let seat = &self.seats[si];
        Some(WindowPlace {
            seat: seat.id,
            output: slot.output().map(|output| seat.outputs[output].id),
            workspace: self.workspace(si, slot).id,
            special: matches!(slot, Slot::ShownSpecial { .. } | Slot::HiddenSpecial(_)),
            minimised: self.is_minimised(window),
        })
    }

    /// Every window's place and state, each as [`Layout::window`] gives it, in one walk of the
    /// workspaces: its cost grows with the windows, where asking [`Layout::window`] for each
    /// window of a busy workspace grows with their square. In no promised order.
    pub fn window_states(&self) -> Vec<(WindowId, WindowInfo)> {
        let mut states = Vec::with_capacity(self.windows.len());
        for seat in &self.seats {
            let on_outputs = seat.outputs.iter().flat_map(|output| {
                let main = output
                    .workspaces
                    .iter()
                    .map(move |w| (w, Some(output.id), false));
                main.chain(
                    output
                        .special
                        .iter()
                        .map(move |w| (w, Some(output.id), true)),
                )
            });
            let elsewhere = (seat.detached.iter().map(|w| (w, None, false)))
                .chain(seat.hidden_specials.iter().map(|w| (w, None, true)));
            for (workspace, output, special) in on_outputs.chain(elsewhere) {
                workspace.window_states(|window, state| {
                    let fake_fullscreen = self
                        .windows
                        .get(&window)
                        .is_some_and(|record| record.fake_fullscreen);
                    states.push((
                        window,
                        WindowInfo {
                            seat: seat.id,
                            output,
                            workspace: workspace.name.clone(),
                            special,
                            floating: state.floating,
                            fullscreen: state.fullscreen,
                            fake_fullscreen,
                            full_width: state.full_width,
                            pinned: state.pinned,
                            minimised: state.minimised,
                        },
                    ));
                });
            }
        }
        states
    }

    /// Where a window is and its state. Its workspace is found from the window's record, at a
    /// cost that grows with its seat's workspaces, never with their windows; its state is read
    /// from that workspace, at a cost that grows with that workspace's floating windows and, in
    /// scrolling columns, its tiled windows, and for a minimised window with its workspace's
    /// minimised windows.
    pub fn window(&self, window: WindowId) -> Option<WindowInfo> {
        let (si, slot) = self.find_window(window).ok()?;
        let seat = &self.seats[si];
        let record = self.windows.get(&window)?;
        let workspace = self.workspace(si, slot);
        let (output, special) = match slot {
            Slot::Output { output, .. } => (Some(seat.outputs[output].id), false),
            Slot::ShownSpecial { output } => (Some(seat.outputs[output].id), true),
            Slot::Detached(_) => (None, false),
            Slot::HiddenSpecial(_) => (None, true),
        };
        let mut info = WindowInfo {
            seat: seat.id,
            output,
            workspace: workspace.name.clone(),
            special,
            floating: workspace.floating.contains(window),
            fullscreen: workspace.is_fullscreen(window),
            fake_fullscreen: record.fake_fullscreen,
            full_width: workspace.is_full_width(window),
            pinned: workspace.floating.is_pinned(window),
            minimised: false,
        };
        if let Some(state) = workspace.minimised_state(window) {
            info.floating = state.floating;
            info.fullscreen = state.fullscreen;
            info.full_width = state.full_width;
            info.pinned = state.pinned;
            info.minimised = true;
        }
        Some(info)
    }

    /// The workspaces of an output, in order.
    pub fn workspaces(&self, output: OutputId) -> Result<Vec<WorkspaceInfo>, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        let o = &self.seats[si].outputs[oi];
        Ok(o.workspaces
            .iter()
            .enumerate()
            .map(|(i, w)| WorkspaceInfo {
                id: w.id,
                name: w.name.clone(),
                shown: i == o.shown,
                tiling: w.tiling_kind(),
                windows: w.windows(),
            })
            .collect())
    }

    /// The name of the special workspace shown over an output.
    pub fn shown_special(&self, output: OutputId) -> Result<Option<String>, LayoutError> {
        let (si, oi) = self.output_index(output)?;
        Ok(self.seats[si].outputs[oi]
            .special
            .as_ref()
            .and_then(|s| s.name.clone()))
    }

    /// The name of the workspace `workspace`, wherever it is, special ones and those without an
    /// output included; none for an unnamed workspace and for one the model does not hold. Its
    /// cost grows with the workspaces, never with the windows: what names the workspace of a
    /// window [`Layout::arrange`] placed, from its [`Placed::workspace`], where
    /// [`Layout::window`] would also read the window's state from its workspace's windows.
    pub fn workspace_name(&self, workspace: WorkspaceId) -> Option<&str> {
        self.seats
            .iter()
            .flat_map(|seat| {
                seat.outputs
                    .iter()
                    .flat_map(|output| output.workspaces.iter().chain(&output.special))
                    .chain(&seat.detached)
                    .chain(&seat.hidden_specials)
            })
            .find(|candidate| candidate.id == workspace)
            .and_then(|found| found.name.as_deref())
    }

    /// The windows of `seat`'s workspace named `name`, as [`Layout::workspaces`] lists them: its
    /// tiled windows in reading order, then its floating ones; none for an unknown seat or name.
    /// What a caller reads before an operation renames or empties the workspace. Its cost grows
    /// with the seat's workspaces and that workspace's windows.
    pub fn named_workspace_windows(&self, seat: SeatId, name: &str) -> Vec<WindowId> {
        let Ok(si) = self.seat_index(seat) else {
            return Vec::new();
        };
        self.named_slot(si, name)
            .map(|slot| self.workspace(si, slot).windows())
            .unwrap_or_default()
    }

    /// Checks every rule the model keeps, and says which one is broken. Its cost grows with the
    /// number of windows and workspaces; it is meant for tests.
    pub fn check_invariants(&self) -> Result<(), String> {
        let mut seen: HashMap<WindowId, (SeatId, WorkspaceId)> = HashMap::new();
        for seat in &self.seats {
            let mut names: Vec<&str> = Vec::new();
            let mut special_names: Vec<&str> = Vec::new();
            if !seat.outputs.is_empty() && seat.active >= seat.outputs.len() {
                return Err(format!(
                    "seat {:?}'s active output is out of range",
                    seat.id
                ));
            }
            for output in &seat.outputs {
                let area = output.area(self.options.gap, &self.windows);
                self.check_output(output, &area)?;
                for (i, ws) in output.workspaces.iter().enumerate() {
                    names.extend(ws.name.as_deref());
                    // `tidy` fits the view of every workspace of an output, shown or not.
                    ws.check(Some(&area))
                        .map_err(|e| format!("workspace {i} of output {:?}: {e}", output.id))?;
                    if i != output.shown && ws.floating.pinned().next().is_some() {
                        return Err("a pinned window is on a workspace not shown".to_owned());
                    }
                    record_windows(&mut seen, seat.id, ws)?;
                }
                if let Some(special) = &output.special {
                    special_names.extend(special.name.as_deref());
                    special.check(Some(&area))?;
                    if special.floating.pinned().next().is_some() {
                        return Err("a pinned window is on a special workspace".to_owned());
                    }
                    record_windows(&mut seen, seat.id, special)?;
                }
            }
            if !seat.outputs.is_empty() && !seat.detached.is_empty() {
                return Err(format!(
                    "seat {:?} has outputs and workspaces without one",
                    seat.id
                ));
            }
            for ws in &seat.detached {
                names.extend(ws.name.as_deref());
                ws.check(None)?;
                record_windows(&mut seen, seat.id, ws)?;
            }
            for ws in &seat.hidden_specials {
                special_names.extend(ws.name.as_deref());
                if ws.is_empty() {
                    return Err("an empty special workspace is kept hidden".to_owned());
                }
                if ws.floating.pinned().next().is_some() {
                    return Err("a pinned window is on a special workspace".to_owned());
                }
                ws.check(None)?;
                record_windows(&mut seen, seat.id, ws)?;
            }
            for list in [&mut names, &mut special_names] {
                let count = list.len();
                list.sort_unstable();
                list.dedup();
                if list.len() != count {
                    return Err(format!("seat {:?} has two workspaces of one name", seat.id));
                }
            }
        }
        if seen.len() != self.windows.len() {
            return Err(format!(
                "{} windows are placed, {} are known",
                seen.len(),
                self.windows.len()
            ));
        }
        for (window, (seat, _)) in &seen {
            match self.windows.get(window) {
                Some(record) if record.seat == *seat => {}
                _ => return Err(format!("window {window:?} is placed on the wrong seat")),
            }
        }
        self.check_workspace_index(&seen)?;
        self.check_window_states()?;
        for seat in &self.seats {
            let (Some(focused), Some(output)) =
                (self.focused(seat.id), self.active_output(seat.id))
            else {
                continue;
            };
            let drawn = self.arrange(output).map_err(|e| format!("{e:?}"))?;
            if !drawn.iter().any(|p| p.window == focused && p.activated) {
                return Err(format!(
                    "seat {:?} focuses {focused:?}, which is not drawn",
                    seat.id
                ));
            }
        }
        for (window, record) in &self.windows {
            if record.float_after_fullscreen && !self.window(*window).is_some_and(|i| i.fullscreen)
            {
                return Err(format!(
                    "{window:?} would float back, but it is not fullscreen"
                ));
            }
            if record.sizing.floating_size_asked.is_some()
                && !self.window(*window).is_some_and(|i| i.floating)
            {
                return Err(format!(
                    "{window:?} is asked a floating size, but it does not float"
                ));
            }
        }
        self.check_ids()
    }

    /// [`Layout::window_states`] and [`Layout::window_place`] give each window what
    /// [`Layout::window`] gives it, and every window once.
    fn check_window_states(&self) -> Result<(), String> {
        let states = self.window_states();
        let given: HashSet<WindowId> = states.iter().map(|(window, _)| *window).collect();
        let held: HashSet<WindowId> = self.windows.keys().copied().collect();
        if given.len() != states.len() || given != held {
            return Err(format!(
                "window_states gives {} windows, {} of them once, where the model holds {}",
                states.len(),
                given.len(),
                held.len()
            ));
        }
        for (window, state) in states {
            let info = self.window(window);
            if info.as_ref() != Some(&state) {
                return Err(format!(
                    "window_states gives {window:?} {state:?}, window {info:?}"
                ));
            }
            let place = self.window_place(window);
            let expected = WindowPlace {
                seat: state.seat,
                output: state.output,
                workspace: self.windows[&window].workspace,
                special: state.special,
                minimised: state.minimised,
            };
            if place != Some(expected) {
                return Err(format!("window_place gives {window:?} {place:?}"));
            }
        }
        Ok(())
    }

    /// Checks the index of each window's workspace both ways, and each record's minimised flag
    /// against its workspace, against `seen`, the seat and the
    /// workspace each window was found in by walking every workspace: each window's record names
    /// the workspace that holds it, which `find_window` finds; and every window a workspace holds
    /// is indexed there. A record left stale by a move would send operations on that window to a
    /// workspace without it.
    fn check_workspace_index(
        &self,
        seen: &HashMap<WindowId, (SeatId, WorkspaceId)>,
    ) -> Result<(), String> {
        for (window, record) in &self.windows {
            let holder = seen.get(window).map(|&(_, workspace)| workspace);
            let found = self
                .find_window(*window)
                .ok()
                .map(|(si, slot)| self.workspace(si, slot).id);
            if holder != Some(record.workspace) || found != Some(record.workspace) {
                return Err(format!(
                    "{window:?} is indexed on {:?}, found on {found:?}, but held by {holder:?}",
                    record.workspace
                ));
            }
            let held_minimised = self
                .find_window(*window)
                .is_ok_and(|(si, slot)| self.workspace(si, slot).is_minimised(*window));
            if record.minimised != held_minimised {
                return Err(format!(
                    "{window:?}'s record says minimised {}, its workspace {held_minimised}",
                    record.minimised
                ));
            }
        }
        for (window, &(_, workspace)) in seen {
            if self.windows.get(window).map(|r| r.workspace) != Some(workspace) {
                return Err(format!(
                    "{workspace:?} holds {window:?}, which is not indexed there"
                ));
            }
        }
        Ok(())
    }

    /// Checks the ids the model gave: each workspace's and each column's unique across the whole
    /// layout, and handed out by its counter, so that the next one given is new.
    fn check_ids(&self) -> Result<(), String> {
        let mut workspaces = HashSet::new();
        let mut columns = HashSet::new();
        for seat in &self.seats {
            let every_workspace = seat
                .outputs
                .iter()
                .flat_map(|o| o.workspaces.iter().chain(&o.special))
                .chain(&seat.detached)
                .chain(&seat.hidden_specials);
            for workspace in every_workspace {
                if !self.ids.gave_workspace(workspace.id) || !workspaces.insert(workspace.id) {
                    return Err(format!(
                        "{:?} is held twice, or was never handed out",
                        workspace.id
                    ));
                }
                for column in workspace.column_ids() {
                    if !self.ids.gave_column(column) || !columns.insert(column) {
                        return Err(format!("{column:?} is held twice, or was never handed out"));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_output(&self, output: &Output, area: &Area) -> Result<(), String> {
        let workspaces = &output.workspaces;
        if workspaces.is_empty() || output.shown >= workspaces.len() {
            return Err(format!(
                "output {:?} shows no workspace of its own",
                output.id
            ));
        }
        let last = workspaces.len() - 1;
        for (i, ws) in workspaces.iter().enumerate() {
            let allowed = i == output.shown || (self.options.dynamic_workspaces && i == last);
            if ws.name.is_none() && ws.is_empty() && !allowed {
                return Err(format!(
                    "output {:?} keeps empty unnamed workspace {i}",
                    output.id
                ));
            }
        }
        if self.options.dynamic_workspaces {
            let last = &workspaces[last];
            if last.name.is_some() || !last.is_empty() {
                return Err(format!(
                    "output {:?} has no empty workspace last",
                    output.id
                ));
            }
        }
        let placed = self
            .arrange(output.id)
            .map_err(|e| format!("arranging output {:?}: {e:?}", output.id))?;
        self.check_placed(output, area, &placed)
    }

    /// Checks what an output shows: rectangles finite and on the grid, with an area (dwindle's own
    /// check allows an empty one in an empty slot); sizes asked finite and whole, at least 1 on
    /// each axis but 0 on an axis a floating window chooses itself; fullscreen windows inside the
    /// output and centred on it; tiled windows apart from one another, never above the working
    /// area, and in dwindle inside it. Scrolling columns check their own heights
    /// ([`Workspace::check`]): they may overflow downwards when their windows' minimums do not
    /// fit (ADR-0026).
    fn check_placed(&self, output: &Output, area: &Area, placed: &[Placed]) -> Result<(), String> {
        let shown = &output.workspaces[output.shown];
        let layers: [(&Workspace, Vec<&Placed>); 2] = [
            (
                shown,
                placed.iter().filter(|p| shown.contains(p.window)).collect(),
            ),
            match &output.special {
                Some(special) => (
                    special,
                    placed
                        .iter()
                        .filter(|p| special.contains(p.window))
                        .collect(),
                ),
                None => (shown, Vec::new()),
            },
        ];
        for p in placed {
            let r = &p.rect;
            if ![r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()) {
                return Err(format!("{:?} is at {r:?}", p.window));
            }
            if !area.scale.is_rect_on_grid(r) {
                return Err(format!("{:?} at {r:?} is off the physical grid", p.window));
            }
            check_configure(p)?;
        }
        for (workspace, placed) in layers {
            let dwindle = workspace.tiling_kind() == Tiling::Dwindle;
            for p in &placed {
                if !p.rect.has_area() && !(dwindle && p.tiled) {
                    return Err(format!("{:?} is drawn empty at {:?}", p.window, p.rect));
                }
            }
            let tiled: Vec<&&Placed> = placed
                .iter()
                .filter(|p| p.tiled && !workspace.is_maximized(p.window))
                .collect();
            for p in &tiled {
                if workspace.is_fullscreen(p.window) {
                    check_fullscreen(p, area)?;
                } else if p.rect.y < area.working.y - 1e-6
                    || (dwindle && !p.rect.is_inside(&area.working))
                {
                    return Err(format!("tiled {:?} leaves the working area", p.window));
                }
            }
            for (i, a) in tiled.iter().enumerate() {
                for b in &tiled[i + 1..] {
                    if a.rect.overlaps(&b.rect) {
                        return Err(format!("tiled {:?} and {:?} overlap", a.window, b.window));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Checks the size a window is asked: finite and whole on each axis, at least 1, or 0 for a
/// floating window that chooses that axis itself.
fn check_configure(p: &Placed) -> Result<(), String> {
    let axis = |v: f64| v.is_finite() && v == v.round() && (v >= 1.0 || (!p.tiled && v == 0.0));
    if !(axis(p.configure.w) && axis(p.configure.h)) {
        return Err(format!("{:?} is asked {:?}", p.window, p.configure));
    }
    Ok(())
}

/// Checks a fullscreen window: inside its output's height and size, centred on it vertically to
/// a physical pixel. Horizontally, a fullscreen column out of view lies beside the output.
fn check_fullscreen(p: &Placed, area: &Area) -> Result<(), String> {
    let (rect, output) = (p.rect, area.output);
    let tolerance = 1.0 / area.scale.get() + 1e-6;
    let inside = rect.y >= output.y - 1e-6
        && rect.bottom() <= output.bottom() + 1e-6
        && rect.w <= output.w + 1e-6;
    let centred = ((rect.y - output.y) - (output.bottom() - rect.bottom())).abs() <= tolerance;
    // Across, a fullscreen window is centred on its column's tile, which the view may shift off
    // the output; the scenarios check that centring.
    if !(inside && centred) {
        return Err(format!("fullscreen {:?} is at {rect:?}", p.window));
    }
    Ok(())
}

/// Whether, in dwindle, another window than `window` is fullscreen: it holds the screen, a client
/// may then not take it (the owner's choice: games first, ADR-0019). In dwindle a fullscreen
/// window has the tiles' focus, so it holds the screen whether it has the seat's focus or a
/// floating window over it has, its own dialog among them. Scrolling columns let several windows
/// be fullscreen, each in its own column, so nothing is taken there.
fn screen_held_by_another(workspace: &Workspace, window: WindowId) -> bool {
    screen_holder(workspace).is_some_and(|holder| holder != window)
}

/// The window whose fullscreen holds `workspace`'s screen: dwindle's fullscreen window, which
/// [`screen_held_by_another`] explains; none in scrolling columns.
fn screen_holder(workspace: &Workspace) -> Option<WindowId> {
    match &workspace.tiling {
        TilingLayout::Dwindle(d) => d.fullscreen_window(),
        TilingLayout::Scrolling(_) => None,
    }
}

/// Brings the pinned windows of an output's workspaces over to the workspace it shows, on top,
/// without taking the focus: a pinned window shows over whichever workspace its output shows.
/// Each one brought over names that workspace in its record in `windows`.
fn gather_pinned(output: &mut Output, gap: f64, windows: &mut Windows) {
    let shown = output.shown;
    let mut gathered = Vec::new();
    {
        // The area reads the records, which change once it is gone.
        let area = output.area(gap, windows);
        for index in 0..output.workspaces.len() {
            if index == shown {
                continue;
            }
            let pinned: Vec<WindowId> = output.workspaces[index].floating.pinned().collect();
            for window in pinned {
                if let Some(Some((rect, _))) = output.workspaces[index].remove(window, Some(&area))
                {
                    let to = &mut output.workspaces[shown];
                    to.add_floating(window, Some(rect), rect.size(), Some(&area), false);
                    to.floating.set_pinned(window, true);
                    gathered.push(window);
                }
            }
        }
    }
    // A pinned window moves to another workspace here too, out of any operation that names it:
    // its record follows it, so that `find_window` finds it where it now is. An output added a
    // moment ago may have no workspace yet, and then gathered nothing.
    let Some(shown_id) = output.workspaces.get(shown).map(|w| w.id) else {
        return;
    };
    for window in gathered {
        if let Some(record) = windows.get_mut(&window) {
            record.workspace = shown_id;
        }
    }
}

/// Records the windows of a workspace as placed on `seat`, in that workspace; a window placed
/// twice is an error.
fn record_windows(
    seen: &mut HashMap<WindowId, (SeatId, WorkspaceId)>,
    seat: SeatId,
    workspace: &Workspace,
) -> Result<(), String> {
    for window in workspace.windows() {
        if seen.insert(window, (seat, workspace.id)).is_some() {
            return Err(format!("window {window:?} is placed twice"));
        }
    }
    Ok(())
}

/// Where `window` is drawn on `area`, if it is.
fn drawn_rect(workspace: &Workspace, window: WindowId, area: &Area) -> Option<Rect> {
    let mut placed = Vec::new();
    workspace.arrange(area, &mut placed);
    placed
        .into_iter()
        .find(|a| a.window == window)
        .map(|a| a.rect)
}

/// Where a dialog of `size` opens, relative to the working area: centred on its parent as drawn,
/// kept on the working area, its top-left corner first (niri: src/layout/workspace.rs:696-704,
/// src/utils/mod.rs:521-531). None when the parent is not drawn: the dialog is then centred on
/// the working area.
fn rect_over_parent(
    workspace: &Workspace,
    parent: WindowId,
    size: Size,
    area: &Area,
) -> Option<Rect> {
    let over = drawn_rect(workspace, parent, area)?;
    let x = over.x + (over.w - size.w) / 2.0 - area.working.x;
    let y = over.y + (over.h - size.h) / 2.0 - area.working.y;
    let x = x.min(area.working.w - size.w).max(0.0);
    let y = y.min(area.working.h - size.h).max(0.0);
    Some(Rect::new(x, y, size.w, size.h))
}

/// What decides a window's size as `options` open it: its client's limits and committed size. A
/// rule's size is not yet counted: it is, once the window is known to float.
fn opening_sizing(options: &OpenOptions) -> Sizing {
    Sizing {
        min: options.min_size,
        max: options.max_size,
        committed: options.committed,
        floating_size_set: false,
        floating_size_asked: None,
    }
}

/// How a window opening on `workspace` with `options` and `sizing` opens: whether it floats, and
/// whether it is fullscreen. It is fullscreen when it asks, unless another window's fullscreen
/// holds the workspace's screen: behind a fullscreen game in dwindle, it opens normally. It
/// floats when asked to, as a dialog, when its height is fixed, or, in dwindle, when its maximum
/// is smaller than the slot it would split, read on `area`, its workspace's output's, if any.
fn opening_shape(
    workspace: &Workspace,
    options: &OpenOptions,
    sizing: &Sizing,
    area: Option<&Area>,
) -> (bool, bool) {
    let fullscreen = options.fullscreen && screen_holder(workspace).is_none();
    let floats = options.floating
        || options.parent.is_some()
        || sizing.fixed_height()
        || area.is_some_and(|area| maximum_too_small(workspace, area, sizing.max));
    (floats, fullscreen)
}

/// Whether, in dwindle, a window of maximum size `max` cannot fill the slot it would split, the
/// working area when the tree is empty: it then opens floating, as in Hyprland
/// (src/layout/algorithm/tiled/dwindle/DwindleAlgorithm.cpp:107-115). 0 on an axis is no maximum.
fn maximum_too_small(workspace: &Workspace, area: &Area, max: Size) -> bool {
    let TilingLayout::Dwindle(dwindle) = &workspace.tiling else {
        return false;
    };
    let space = dwindle.opening_slot(area).unwrap_or(area.working);
    (max.w > 0.0 && max.w < space.w) || (max.h > 0.0 && max.h < space.h)
}

/// The widest size, in logical units, a window or an output may have: 25 times a 4K output's
/// width at scale 1. Beyond it, numbers mean nothing and only push other windows away. Sizes and
/// limits above it are refused; the compositor clamps what clients ask to it.
pub const MAX_SIZE: f64 = 100_000.0;
/// The farthest an output or a floating window may lie from the origin, in logical units.
const MAX_COORDINATE: f64 = 1_000_000.0;
/// The widest gap.
const MAX_GAP: f64 = 1_000.0;

fn valid_size(size: Size) -> bool {
    (f64::MIN_POSITIVE..=MAX_SIZE).contains(&size.w)
        && (f64::MIN_POSITIVE..=MAX_SIZE).contains(&size.h)
}

/// Minimum and maximum sizes, 0 on an axis for none: finite, between 0 and [`MAX_SIZE`], and a
/// maximum never below the minimum on its axis.
fn valid_limits(min: Size, max: Size) -> bool {
    let axis = |min: f64, max: f64| {
        (0.0..=MAX_SIZE).contains(&min)
            && (0.0..=MAX_SIZE).contains(&max)
            && (max == 0.0 || max >= min)
    };
    axis(min.w, max.w) && axis(min.h, max.h)
}

fn valid_coordinate(value: f64) -> bool {
    (-MAX_COORDINATE..=MAX_COORDINATE).contains(&value)
}

/// The rectangle of an output of `physical_width` × `physical_height` pixels at `scale`, its
/// top-left corner at `corner`, on its pixel grid. Refused for a corner or a size out of range.
fn output_rect(
    corner: Point,
    physical_width: u32,
    physical_height: u32,
    scale: Scale,
) -> Result<Rect, LayoutError> {
    let logical = |pixels: u32| f64::from(pixels) / scale.get();
    let size = Size {
        w: logical(physical_width),
        h: logical(physical_height),
    };
    if !valid_coordinate(corner.x) || !valid_coordinate(corner.y) || !valid_size(size) {
        return Err(LayoutError::InvalidValue);
    }
    Ok(scale.snap_rect(Rect::new(corner.x, corner.y, size.w, size.h)))
}

/// A proportion between [`ColumnWidth::MIN_PROPORTION`] and 1, or a fixed width up to
/// [`MAX_SIZE`].
fn valid_width(width: ColumnWidth) -> bool {
    match width {
        ColumnWidth::Proportion(share) => (ColumnWidth::MIN_PROPORTION..=1.0).contains(&share),
        ColumnWidth::Fixed(width) => (f64::MIN_POSITIVE..=MAX_SIZE).contains(&width),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputConfig;
    use yuna_types::Point;

    const SEAT: SeatId = SeatId(1);

    /// One seat with one output of 1920 × 1080 at scale 1, gaps of 16, `tiling` for new
    /// workspaces.
    fn one_output(tiling: Tiling) -> Layout {
        let mut layout = Layout::new(Options {
            default_tiling: tiling,
            ..Options::default()
        })
        .unwrap();
        layout.add_seat(SEAT).unwrap();
        let config = OutputConfig {
            position: Point { x: 0.0, y: 0.0 },
            physical_width: 1920,
            physical_height: 1080,
            scale: 1.0,
        };
        layout.add_output(SEAT, OutputId(1), config).unwrap();
        layout
    }

    /// Opens `window` with `options`: it is asked the size [`Layout::size_on_open`] foretold,
    /// drawn or hidden, which is returned.
    #[track_caller]
    fn open_foretold(layout: &mut Layout, window: u64, options: OpenOptions) -> Size {
        let foretold = layout.size_on_open(SEAT, &options).unwrap();
        layout.open_window(SEAT, WindowId(window), options).unwrap();
        layout.check_invariants().unwrap();
        assert_eq!(layout.asked_size(WindowId(window)), Some(foretold));
        foretold
    }

    /// Behind a fullscreen game in dwindle, a window asking fullscreen opens normally, hidden:
    /// it is foretold the half of the game's slot it takes.
    #[test]
    fn a_window_opening_behind_a_fullscreen_one_is_foretold_its_slot() {
        let mut layout = one_output(Tiling::Dwindle);
        let fullscreen = OpenOptions {
            fullscreen: true,
            ..OpenOptions::default()
        };
        open_foretold(&mut layout, 1, fullscreen.clone());
        let behind = open_foretold(&mut layout, 2, fullscreen);
        assert_eq!(
            behind,
            Size {
                w: 936.0,
                h: 1048.0
            }
        );
        let shown = layout.arrange(OutputId(1)).unwrap();
        assert!(shown.iter().all(|placed| placed.window != WindowId(2)));
    }

    /// A dialog of a window on a hidden special workspace opens there, with no output: a rule's
    /// size, 300.4 × 200.6, is asked in whole units, off any pixel grid.
    #[test]
    fn a_dialog_on_a_hidden_special_workspace_is_foretold_its_rule_s_size() {
        let mut layout = one_output(Tiling::Scrolling);
        layout.toggle_special(SEAT, "scratch").unwrap();
        open_foretold(&mut layout, 1, OpenOptions::default());
        layout.toggle_special(SEAT, "scratch").unwrap();
        let dialog = OpenOptions {
            parent: Some(WindowId(1)),
            size: Some(Size { w: 300.4, h: 200.6 }),
            ..OpenOptions::default()
        };
        assert_eq!(
            open_foretold(&mut layout, 2, dialog),
            Size { w: 300.0, h: 201.0 }
        );
        let info = layout.window(WindowId(2)).unwrap();
        assert!(info.special && info.output.is_none());
    }

    /// A window opening on a named workspace that does not exist yet opens on it, made on the
    /// active output and not shown, as a new column of an empty workspace; in dwindle, the whole
    /// working area.
    #[test]
    fn a_window_on_a_workspace_not_made_yet_is_foretold_its_size() {
        for (tiling, expected) in [
            (
                Tiling::Scrolling,
                Size {
                    w: 936.0,
                    h: 1048.0,
                },
            ),
            (
                Tiling::Dwindle,
                Size {
                    w: 1888.0,
                    h: 1048.0,
                },
            ),
        ] {
            let mut layout = one_output(tiling);
            open_foretold(&mut layout, 1, OpenOptions::default());
            let elsewhere = OpenOptions {
                workspace: Some("elsewhere".to_owned()),
                ..OpenOptions::default()
            };
            assert_eq!(open_foretold(&mut layout, 2, elsewhere), expected);
            assert_eq!(
                layout.window(WindowId(2)).unwrap().workspace.as_deref(),
                Some("elsewhere")
            );
        }
    }

    /// Without an output, a window is foretold 0 × 0, to choose its own size, and refused what
    /// opening it would refuse.
    #[test]
    fn a_seat_without_an_output_is_foretold_no_size() {
        let mut layout = Layout::new(Options::default()).unwrap();
        layout.add_seat(SEAT).unwrap();
        assert_eq!(
            layout.size_on_open(SEAT, &OpenOptions::default()),
            Ok(Size::default())
        );
        let nonsense = OpenOptions {
            size: Some(Size { w: -1.0, h: 1.0 }),
            ..OpenOptions::default()
        };
        assert_eq!(
            layout.size_on_open(SEAT, &nonsense),
            Err(LayoutError::InvalidValue)
        );
        layout
            .open_window(SEAT, WindowId(1), OpenOptions::default())
            .unwrap();
        assert_eq!(layout.asked_size(WindowId(1)), None);
    }
}
