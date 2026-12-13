//! One workspace: its tiled windows, in scrolling columns or dwindle, and its floating windows.

use crate::area::Area;
use crate::dwindle::Dwindle;
use crate::floating::Floating;
use crate::ids::Ids;
use crate::scrolling::{ColumnWidth, Scrolling, StripPlace};
use crate::{ColumnId, Direction, Layer, OutputId, Tiling, WindowId, WorkspaceId, WorkspaceView};
use yuna_types::{Rect, Size};

/// A window as its workspace places it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Arranged {
    pub window: WindowId,
    /// Where it is drawn, on the physical grid.
    pub rect: Rect,
    /// The size its client is asked, in whole logical units; 0 on an axis to let it choose.
    pub configure: Size,
    pub layer: Layer,
    /// Its column, for [`Layer::Strip`] alone.
    pub column: Option<ColumnId>,
    pub fullscreen: bool,
}

/// How a workspace tiles its windows.
#[derive(Debug, Clone)]
pub(crate) enum TilingLayout {
    Scrolling(Scrolling),
    Dwindle(Dwindle),
}

/// A window's state in its workspace, as [`Workspace::window_states`] gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowState {
    pub floating: bool,
    /// Really fullscreen: a tiled window's column or dwindle's fullscreen slot.
    pub fullscreen: bool,
    /// Its column is full width (scrolling), or it is maximised (dwindle).
    pub full_width: bool,
    pub pinned: bool,
    /// Out of the layout; the states above are those it comes back with.
    pub minimised: bool,
}

/// A window minimised on its workspace, out of its layout, with the place it comes back to
/// ([ADR-0168](../../../docs/adr/0168-yuna-minimises-a-window-out-of-the-layout-silent-back-in-its-place.md)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Minimised {
    pub window: WindowId,
    pub place: Place,
}

/// Where a minimised window comes back to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Place {
    /// Tiled: its place on the strip in scrolling columns, none in dwindle; whether it was
    /// fullscreen, and whether its column was full width or it was maximised.
    Tiled {
        strip: Option<StripPlace>,
        fullscreen: bool,
        full_width: bool,
    },
    /// Floating, at `rect`, relative to the working area; `pinned` over its output's workspaces.
    Floating { rect: Rect, pinned: bool },
}

impl Place {
    /// The states a window minimised at this place comes back with.
    fn state(self) -> WindowState {
        match self {
            Place::Tiled {
                fullscreen,
                full_width,
                ..
            } => WindowState {
                floating: false,
                fullscreen,
                full_width,
                pinned: false,
                minimised: true,
            },
            Place::Floating { pinned, .. } => WindowState {
                floating: true,
                fullscreen: false,
                full_width: false,
                pinned,
                minimised: true,
            },
        }
    }
}

/// A workspace.
#[derive(Debug, Clone)]
pub(crate) struct Workspace {
    /// Given by the model when it creates the workspace, kept for its life.
    pub id: WorkspaceId,
    /// Named workspaces persist until removed; unnamed ones go when empty and not shown.
    pub name: Option<String>,
    /// The output this workspace goes back to when that output returns after being removed
    /// (niri's "original monitor"). See [`Workspace::settle_on`].
    pub home: Option<OutputId>,
    /// It was the workspace its home output showed when that output was removed, so that the
    /// output shows it again when it returns.
    pub was_shown_at_home: bool,
    pub tiling: TilingLayout,
    pub floating: Floating,
    /// Whether focus is among the floating windows rather than the tiled ones. Only true while a
    /// window floats.
    pub focus_floating: bool,
    /// Its minimised windows, in the order they were minimised: they hold the workspace as its
    /// other windows do, but are neither arranged nor focused.
    pub minimised: Vec<Minimised>,
}

impl Workspace {
    pub fn new(
        id: WorkspaceId,
        name: Option<String>,
        home: Option<OutputId>,
        tiling: Tiling,
    ) -> Workspace {
        Workspace {
            id,
            name,
            home,
            was_shown_at_home: false,
            tiling: match tiling {
                Tiling::Scrolling => TilingLayout::Scrolling(Scrolling::default()),
                Tiling::Dwindle => TilingLayout::Dwindle(Dwindle::default()),
            },
            floating: Floating::default(),
            focus_floating: false,
            minimised: Vec::new(),
        }
    }

    /// A window opened on this workspace while it is on `output`: an unnamed workspace, or one
    /// without a home, makes `output` its home, so that the workspaces in use stay where they are.
    /// A named workspace keeps the home it was given, as in niri since 25.02.
    pub fn settle_on(&mut self, output: OutputId) {
        if (self.name.is_none() || self.home.is_none()) && self.home != Some(output) {
            self.home = Some(output);
            self.was_shown_at_home = false;
        }
    }

    /// Which tiling layout this workspace uses.
    pub fn tiling_kind(&self) -> Tiling {
        match self.tiling {
            TilingLayout::Scrolling(_) => Tiling::Scrolling,
            TilingLayout::Dwindle(_) => Tiling::Dwindle,
        }
    }

    /// Whether it holds no window, minimised ones included.
    pub fn is_empty(&self) -> bool {
        self.arranges_nothing() && self.minimised.is_empty()
    }

    /// Whether no window is in its layout, tiled or floating: minimised ones are not.
    pub fn arranges_nothing(&self) -> bool {
        self.tiled_is_empty() && self.floating.is_empty()
    }

    fn tiled_is_empty(&self) -> bool {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.is_empty(),
            TilingLayout::Dwindle(d) => d.is_empty(),
        }
    }

    /// The ids of its scrolling columns, left to right; none in dwindle.
    pub fn column_ids(&self) -> Vec<ColumnId> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.column_ids().collect(),
            TilingLayout::Dwindle(_) => Vec::new(),
        }
    }

    /// The tiled windows, in the layout's reading order.
    pub fn tiled_windows(&self) -> Vec<WindowId> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.windows().collect(),
            TilingLayout::Dwindle(d) => d.windows(),
        }
    }

    /// Every window: the tiled ones, then the floating ones bottom to top, then the minimised
    /// ones in the order they were minimised.
    pub fn windows(&self) -> Vec<WindowId> {
        let mut windows = self.tiled_windows();
        windows.extend(self.floating.windows());
        windows.extend(self.minimised.iter().map(|m| m.window));
        windows
    }

    /// Whether `window` is in its layout, tiled or floating; a minimised one is not.
    pub fn contains(&self, window: WindowId) -> bool {
        self.is_tiled(window) || self.floating.contains(window)
    }

    /// Whether `window` is minimised here.
    pub fn is_minimised(&self, window: WindowId) -> bool {
        self.minimised.iter().any(|m| m.window == window)
    }

    /// The states minimised `window` comes back with; none for a window not minimised here.
    pub fn minimised_state(&self, window: WindowId) -> Option<WindowState> {
        self.minimised
            .iter()
            .find(|m| m.window == window)
            .map(|m| m.place.state())
    }

    /// Every window with its state here, the tiled ones then the floating ones, in one walk:
    /// what [`Workspace::is_fullscreen`], [`Workspace::is_full_width`] and the floating windows'
    /// own lookups give each, at a cost that grows with the windows, not their square.
    pub fn window_states(&self, mut each: impl FnMut(WindowId, WindowState)) {
        let tiled = |fullscreen, full_width| WindowState {
            floating: false,
            fullscreen,
            full_width,
            pinned: false,
            minimised: false,
        };
        match &self.tiling {
            TilingLayout::Scrolling(s) => {
                for (window, full_width, fullscreen) in s.windows_with_state() {
                    each(window, tiled(fullscreen, full_width));
                }
            }
            TilingLayout::Dwindle(d) => {
                let (fullscreen, maximized) = (d.fullscreen_window(), d.maximized_window());
                for window in d.windows() {
                    each(
                        window,
                        tiled(fullscreen == Some(window), maximized == Some(window)),
                    );
                }
            }
        }
        for (window, pinned) in self.floating.windows_with_pin() {
            each(
                window,
                WindowState {
                    floating: true,
                    fullscreen: false,
                    full_width: false,
                    pinned,
                    minimised: false,
                },
            );
        }
        for minimised in &self.minimised {
            each(minimised.window, minimised.place.state());
        }
    }

    pub fn is_tiled(&self, window: WindowId) -> bool {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.contains(window),
            TilingLayout::Dwindle(d) => d.contains(window),
        }
    }

    /// The focused tiled window, whichever side has the focus.
    pub fn focused_tiled(&self) -> Option<WindowId> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.focused_window(),
            TilingLayout::Dwindle(d) => d.focused_window(),
        }
    }

    /// The focused window: the focused floating one when focus is among floating windows, else
    /// the focused tiled one.
    pub fn focused(&self) -> Option<WindowId> {
        if self.focus_floating {
            self.floating.focused()
        } else {
            self.focused_tiled()
        }
    }

    /// Whether `window` is fullscreen here.
    pub fn is_fullscreen(&self, window: WindowId) -> bool {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.is_fullscreen(window),
            TilingLayout::Dwindle(d) => d.fullscreen_window() == Some(window),
        }
    }

    /// Whether `window` is full width (scrolling) or maximised (dwindle).
    pub fn is_full_width(&self, window: WindowId) -> bool {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.is_full_width(window),
            TilingLayout::Dwindle(d) => d.maximized_window() == Some(window),
        }
    }

    /// Whether `window` is dwindle's maximised window, which lies over the other tiled ones.
    pub fn is_maximized(&self, window: WindowId) -> bool {
        matches!(&self.tiling, TilingLayout::Dwindle(d) if d.maximized_window() == Some(window))
    }

    /// The fullscreen window drawn over this workspace's tiles, whatever has the focus: a game
    /// stays shown while its dialog or another floating window over it is focused.
    pub fn shown_fullscreen(&self) -> Option<WindowId> {
        match &self.tiling {
            TilingLayout::Scrolling(s) if s.focused_is_fullscreen() => s.focused_window(),
            TilingLayout::Scrolling(_) => None,
            TilingLayout::Dwindle(d) => d.fullscreen_window(),
        }
    }

    /// Whether a fullscreen window holds the focus, so that it covers the output and the floating
    /// windows hide (niri's rule, kept for both layouts: nothing over a game).
    pub fn fullscreen_covers(&self) -> bool {
        if self.focus_floating {
            return false;
        }
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.focused_is_fullscreen(),
            TilingLayout::Dwindle(d) => d.fullscreen_window().is_some(),
        }
    }

    /// Adds `window` to the tiled layout, where a new window goes, and focuses it; a new column
    /// takes its id from `ids`.
    pub fn add_tiled(
        &mut self,
        window: WindowId,
        width: ColumnWidth,
        area: Option<&Area>,
        ids: &mut Ids,
    ) {
        match &mut self.tiling {
            TilingLayout::Scrolling(s) => s.add_window(window, width, area, ids),
            TilingLayout::Dwindle(d) => d.add_window(window),
        }
        if self.focused_tiled() == Some(window) {
            self.focus_floating = false;
        }
    }

    /// The width of `window`'s column and whether it is full width, in scrolling columns.
    pub fn column_width(&self, window: WindowId) -> Option<(ColumnWidth, bool)> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.column_width(window),
            TilingLayout::Dwindle(_) => None,
        }
    }

    /// Adds `window` on top of the floating windows; with `focus`, focuses it, unless a fullscreen
    /// window holds the focus.
    pub fn add_floating(
        &mut self,
        window: WindowId,
        rect: Option<Rect>,
        size: Size,
        area: Option<&Area>,
        focus: bool,
    ) {
        self.floating.add(window, rect, size, area);
        if focus && !self.fullscreen_covers() {
            self.floating.focus(window);
            self.focus_floating = true;
        }
        self.settle_focus_side();
    }

    /// Removes `window`. Returns its floating rectangle and whether it was pinned when it floated,
    /// `Some(None)` when it was tiled, `None` when it is not here.
    pub fn remove(
        &mut self,
        window: WindowId,
        area: Option<&Area>,
    ) -> Option<Option<(Rect, bool)>> {
        let removed = if let Some(floating) = self.floating.remove(window) {
            Some(Some(floating))
        } else {
            let tiled = match &mut self.tiling {
                TilingLayout::Scrolling(s) => s.remove_window(window, area),
                TilingLayout::Dwindle(d) => d.remove_window(window, area),
            };
            tiled.then_some(None)
        };
        self.settle_focus_side();
        removed
    }

    /// Minimises `window`: it leaves the layout as it would close, the focus going to its
    /// neighbour, and is kept with its place. Returns whether it was in the layout here.
    pub fn minimise(&mut self, window: WindowId, area: Option<&Area>) -> bool {
        let strip = match &self.tiling {
            TilingLayout::Scrolling(s) => s.place_of(window),
            TilingLayout::Dwindle(_) => None,
        };
        let fullscreen = self.is_fullscreen(window);
        let full_width = self.is_full_width(window);
        let place = match self.remove(window, area) {
            Some(Some((rect, pinned))) => Place::Floating { rect, pinned },
            Some(None) => Place::Tiled {
                strip,
                fullscreen,
                full_width,
            },
            None => return false,
        };
        self.minimised.push(Minimised { window, place });
        true
    }

    /// Puts minimised `window` back in its place and focuses it: floating at its rectangle,
    /// pinned again if it was; tiled at its place on the strip (see
    /// [`Scrolling::restore_window`]), or, in dwindle or in a strip that was dwindle when it
    /// left, where a new window goes, in a column of `width`; full width or maximised, and
    /// fullscreen, again if it was. Returns whether it was minimised here.
    pub fn restore(
        &mut self,
        window: WindowId,
        width: ColumnWidth,
        area: Option<&Area>,
        ids: &mut Ids,
    ) -> bool {
        let Some(index) = self.minimised.iter().position(|m| m.window == window) else {
            return false;
        };
        match self.minimised.remove(index).place {
            Place::Floating { rect, pinned } => {
                self.add_floating(window, Some(rect), rect.size(), area, true);
                if pinned {
                    self.floating.set_pinned(window, true);
                }
            }
            Place::Tiled {
                strip,
                fullscreen,
                full_width,
            } => {
                match (&mut self.tiling, strip) {
                    (TilingLayout::Scrolling(s), Some(place)) => {
                        s.restore_window(window, place, area, ids);
                    }
                    (TilingLayout::Scrolling(s), None) => {
                        s.add_window(window, width, area, ids);
                        if full_width {
                            s.set_full_width(window, true, area);
                        }
                    }
                    (TilingLayout::Dwindle(d), _) => {
                        d.add_window(window);
                        if full_width {
                            d.set_maximized(window, true);
                        }
                    }
                }
                if fullscreen {
                    self.set_tiled_fullscreen(window, true, area, ids);
                }
            }
        }
        self.focus_window(window, area);
        true
    }

    /// Forgets minimised `window`, which closed; returns whether it was minimised here.
    pub fn forget_minimised(&mut self, window: WindowId) -> bool {
        let before = self.minimised.len();
        self.minimised.retain(|m| m.window != window);
        self.minimised.len() != before
    }

    /// Makes a tiled window fullscreen or not in whichever layout holds it, focus kept on the
    /// floating side only while no fullscreen window covers. A column it leaves for one of its own
    /// takes its id from `ids`.
    pub fn set_tiled_fullscreen(
        &mut self,
        window: WindowId,
        on: bool,
        area: Option<&Area>,
        ids: &mut Ids,
    ) {
        match &mut self.tiling {
            TilingLayout::Scrolling(s) => {
                s.set_fullscreen(window, on, area, ids);
            }
            TilingLayout::Dwindle(d) => {
                d.set_fullscreen(window, on);
            }
        }
        if on && self.focused_tiled() == Some(window) {
            self.focus_floating = false;
        }
    }

    /// Keeps `focus_floating` pointing at a side that has windows.
    fn settle_focus_side(&mut self) {
        if self.focus_floating && self.floating.is_empty() {
            self.focus_floating = false;
        } else if !self.focus_floating && self.tiled_is_empty() && !self.floating.is_empty() {
            self.focus_floating = true;
        }
    }

    /// Focuses `window`, raising it if it floats; returns whether it is here.
    pub fn focus_window(&mut self, window: WindowId, area: Option<&Area>) -> bool {
        if self.floating.focus(window) {
            self.focus_floating = true;
            return true;
        }
        let found = match &mut self.tiling {
            TilingLayout::Scrolling(s) => s.focus_window(window, area),
            TilingLayout::Dwindle(d) => d.focus_window(window),
        };
        if found {
            self.focus_floating = false;
        }
        found
    }

    /// Moves focus in `direction` among the windows of the side that has it.
    pub fn focus(&mut self, direction: Direction, area: Option<&Area>) {
        if self.focus_floating {
            if let Some(next) = self.floating.neighbour(direction) {
                self.floating.focus(next);
            }
            return;
        }
        match (&mut self.tiling, area) {
            (TilingLayout::Scrolling(s), _) => s.focus(direction, area),
            (TilingLayout::Dwindle(d), Some(area)) => d.focus(direction, area),
            (TilingLayout::Dwindle(_), None) => {}
        }
    }

    /// Moves the focused tiled window or column in `direction`. Floating windows do not move by
    /// direction.
    pub fn move_focused(&mut self, direction: Direction, area: Option<&Area>) {
        if self.focus_floating {
            return;
        }
        match (&mut self.tiling, area) {
            (TilingLayout::Scrolling(s), _) => s.move_focused(direction, area),
            (TilingLayout::Dwindle(d), Some(area)) => d.move_focused(direction, area),
            (TilingLayout::Dwindle(_), None) => {}
        }
    }

    /// Switches focus between the floating and the tiled windows, if the other side has any.
    pub fn switch_focus_side(&mut self) {
        let other_has_windows = if self.focus_floating {
            !self.tiled_is_empty()
        } else {
            !self.floating.is_empty()
        };
        if other_has_windows {
            self.focus_floating.toggle();
        }
    }

    /// Changes the tiling layout, keeping the windows' order, the focus, fullscreen and full
    /// width: scrolling to dwindle inserts the windows in reading order, each splitting the one
    /// before; dwindle to scrolling gives each window, in tree order, a column of `width`. Dwindle
    /// holds one fullscreen and one maximised window, and never hides the focused one: there,
    /// only the focused window keeps either state. Column widths and groupings are not kept: the
    /// columns are new, their ids from `ids`.
    pub fn set_tiling(
        &mut self,
        kind: Tiling,
        width: ColumnWidth,
        area: Option<&Area>,
        ids: &mut Ids,
    ) {
        if self.tiling_kind() == kind {
            return;
        }
        let windows = self.tiled_windows();
        let focus = self.focused_tiled();
        // Read in one pass each: asking every window would be quadratic.
        let (fullscreen, full_width): (Vec<WindowId>, Vec<WindowId>) = match &self.tiling {
            TilingLayout::Scrolling(s) => (
                s.fullscreen_windows().collect(),
                s.full_width_windows().collect(),
            ),
            TilingLayout::Dwindle(d) => (
                d.fullscreen_window().into_iter().collect(),
                d.maximized_window().into_iter().collect(),
            ),
        };
        match kind {
            Tiling::Dwindle => {
                let mut dwindle = Dwindle::from_windows(&windows, focus);
                if let Some(focus) = focus {
                    if full_width.contains(&focus) {
                        dwindle.set_maximized(focus, true);
                    }
                    if fullscreen.contains(&focus) {
                        dwindle.set_fullscreen(focus, true);
                    }
                }
                self.tiling = TilingLayout::Dwindle(dwindle);
            }
            Tiling::Scrolling => {
                let mut scrolling = Scrolling::from_windows(&windows, width, focus, ids);
                for &w in &full_width {
                    scrolling.set_full_width(w, true, area);
                }
                for &w in &fullscreen {
                    scrolling.set_fullscreen(w, true, area, ids);
                }
                scrolling.fit_view(area);
                self.tiling = TilingLayout::Scrolling(scrolling);
            }
        }
    }

    /// Where the view is from the focused column, in scrolling columns: see
    /// [`Scrolling::view_from_focused`]. None in dwindle, which has no view to keep.
    pub fn view_from_focused(&self, area: &Area) -> Option<f64> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => Some(s.view_from_focused(area)),
            TilingLayout::Dwindle(_) => None,
        }
    }

    /// Puts the view at `offset` from the focused column, in scrolling columns.
    pub fn set_view_from_focused(&mut self, offset: f64, area: &Area) {
        if let TilingLayout::Scrolling(s) = &mut self.tiling {
            s.set_view_from_focused(offset, area);
        }
    }

    /// The workspace as an output shows it on `area`: its id, its camera and its working area.
    pub fn view(&self, area: &Area) -> WorkspaceView {
        WorkspaceView {
            id: self.id,
            view_x: match &self.tiling {
                TilingLayout::Scrolling(s) => Some(s.view_x()),
                TilingLayout::Dwindle(_) => None,
            },
            working: area.working,
        }
    }

    /// Puts the view back on the focused window after the workspace's area changed.
    pub fn fit_view(&mut self, area: &Area) {
        if let TilingLayout::Scrolling(s) = &mut self.tiling {
            s.fit_view(Some(area));
        }
        self.floating.refit(area);
    }

    /// Every window drawn, with its rectangle and the size it is asked, in drawing order: the
    /// tiled ones, then the floating ones, unless a fullscreen window holds the focus. Linear in
    /// the number of windows, save a scrolling column whose minimum heights do not fit
    /// ([`Scrolling::arrange`]): `arrange` runs after every change.
    pub fn arrange(&self, area: &Area, out: &mut Vec<Arranged>) {
        self.arrange_windows(area, out, false);
    }

    /// Every window, those hidden behind a fullscreen one included, with its rectangle and the
    /// size it is asked: what a window's configure is read from, drawn or not.
    pub fn arrange_with_hidden(&self, area: &Area, out: &mut Vec<Arranged>) {
        self.arrange_windows(area, out, true);
    }

    fn arrange_windows(&self, area: &Area, out: &mut Vec<Arranged>, with_hidden: bool) {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.arrange(area, out),
            TilingLayout::Dwindle(d) => d.arrange(area, out, with_hidden),
        }
        if with_hidden || !self.fullscreen_covers() {
            self.floating.arrange(area, out);
        }
    }

    /// Checks this workspace's own rules.
    pub fn check(&self, area: Option<&Area>) -> Result<(), String> {
        match &self.tiling {
            TilingLayout::Scrolling(s) => s.check(area)?,
            TilingLayout::Dwindle(d) => d.check(area)?,
        }
        if self.focus_floating && self.floating.is_empty() {
            return Err("focus is among floating windows, but none floats".to_owned());
        }
        if !self.arranges_nothing() && self.focused().is_none() {
            return Err("a workspace with windows focuses none".to_owned());
        }
        let windows = self.windows();
        let mut sorted: Vec<u64> = windows.iter().map(|w| w.0).collect();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.len() != windows.len() {
            return Err("a window is twice among the tiled, floating and minimised".to_owned());
        }
        Ok(())
    }
}
