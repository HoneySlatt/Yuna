//! `xwayland-shell-v1`, Yuna's own handler on wayland-server, version 1: how Xwayland pairs each
//! X11 window with the Wayland surface it draws it into
//! ([ADR-0066](../../../../docs/adr/0066-yunas-own-x11-window-manager-on-x11rb.md)).
//!
//! Only a seat's Xwayland sees the global ([`ClientState::xwayland`]). For each window it maps,
//! Xwayland gives a new surface the role (`get_xwayland_surface`), sets a serial on it
//! (`set_serial`), applied at the surface's commit, and sends the same serial to the window's
//! manager in a `WL_SURFACE_SERIAL` client message (`manager/x11_events.rs`). The two meet in
//! either order (`windows.rs`). A surface that has a role already is Xwayland's own mistake, and
//! the only one posted to it as a protocol error: what one X11 client does never ends Xwayland's
//! connection, and with it every X11 program of the seat (ADR-0067). A serial of 0, which the
//! protocol calls invalid, or a second serial on one surface is logged and ignored.
//!
//! The serial is double-buffered in the shell's own record of the surface ([`ShellSurface`]),
//! applied as Smithay applies the surface's state
//! ([ADR-0159](../../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).
//! Smithay's own handler (`src/wayland/xwayland_shell.rs`, MIT) was read: it keeps the serial in
//! the surface's cached state until its commit.

use std::collections::HashMap;

use smithay::wayland::compositor::{get_role, give_role};
use wayland_protocols::xwayland::shell::v1::server::{
    xwayland_shell_v1::{self, XwaylandShellV1},
    xwayland_surface_v1::{self, XwaylandSurfaceV1},
};
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use yuna_surfaces::{Buffered, UpdateNumber};

use crate::state::{ClientState, State};
use crate::waits::next_commit;

/// The role Xwayland's surfaces have.
pub(crate) const SURFACE_ROLE: &str = "xwayland_surface_v1";

/// The version Yuna offers: the protocol's only one.
const VERSION: u32 = 1;

/// The global's data.
pub(crate) struct ShellGlobal;

/// The shell's record of a surface Xwayland gave its role (ADR-0159): its serial, double-buffered,
/// set by `set_serial` and applied with the surface's state, and the serial it was paired by, once
/// an apply gave it one: a surface is paired once.
#[derive(Debug, Default)]
pub(crate) struct ShellSurface {
    serial: Buffered<Option<u64>>,
    paired: Option<u64>,
}

/// The shell's records, by surface: made when Xwayland gives a surface the role, dropped with the
/// surface, so bounded by the surfaces alive. The boundary's calls take these alone.
#[derive(Debug, Default)]
pub(crate) struct ShellSurfaces(HashMap<ObjectId, ShellSurface>);

/// Creates the global.
pub(crate) fn shell_global(display: &DisplayHandle) {
    display.create_global::<State, XwaylandShellV1, _>(VERSION, ShellGlobal);
}

/// The Xwayland a client is, if it is one.
fn server_of(client: &Client) -> Option<u64> {
    client.get_data::<ClientState>()?.xwayland
}

impl GlobalDispatch<XwaylandShellV1, ShellGlobal> for State {
    fn bind(
        _state: &mut State,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<XwaylandShellV1>,
        _global: &ShellGlobal,
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, ());
    }

    /// Xwayland's alone, as the protocol asks: another client neither sees it nor can bind it.
    fn can_view(client: Client, _global: &ShellGlobal) -> bool {
        server_of(&client).is_some()
    }
}

impl Dispatch<XwaylandShellV1, ()> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        shell: &XwaylandShellV1,
        request: xwayland_shell_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            xwayland_shell_v1::Request::GetXwaylandSurface { id, surface } => {
                if get_role(&surface).is_some() || give_role(&surface, SURFACE_ROLE).is_err() {
                    shell.post_error(
                        xwayland_shell_v1::Error::Role,
                        "the surface has a role already",
                    );
                    return;
                }
                state
                    .x11
                    .shell_surfaces
                    .0
                    .insert(surface.id(), ShellSurface::default());
                data_init.init(id, surface);
            }
            // Its surfaces keep their role.
            xwayland_shell_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<XwaylandSurfaceV1, WlSurface> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        _xwayland_surface: &XwaylandSurfaceV1,
        request: xwayland_surface_v1::Request,
        surface: &WlSurface,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            xwayland_surface_v1::Request::SetSerial {
                serial_lo,
                serial_hi,
            } => {
                if !surface.is_alive() {
                    return;
                }
                let serial = u64::from(serial_lo) | (u64::from(serial_hi) << 32);
                if let Some(record) = state.x11.shell_surfaces.0.get_mut(&surface.id()) {
                    *record.serial.pending_mut() = Some(serial);
                    record.serial.commit(next_commit(surface));
                }
            }
            // A pairing made stays.
            xwayland_surface_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

/// The shell's notice that an apply gave a surface its first serial, never 0: the core pairs the
/// surface with its X11 window, or waits for the window, within the commit (ADR-0159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SerialApplied {
    /// The Xwayland whose surface it is.
    pub server: u64,
    pub serial: u64,
}

impl ShellSurfaces {
    /// The boundary: Smithay applied the state of `surface`, which has Xwayland's role, through its
    /// commit `commit`, whose serial applies with it. Returns the notice of a serial applied for the first time; a serial of 0
    /// or a second serial is logged and ignored.
    pub(crate) fn applied(
        &mut self,
        surface: &WlSurface,
        commit: UpdateNumber,
    ) -> Option<SerialApplied> {
        let server = surface.client().as_ref().and_then(server_of)?;
        let record = self.0.get_mut(&surface.id())?;
        record.serial.apply_through(commit);
        let serial = *record.serial.current();
        let before = record.paired;
        if before.is_none() {
            record.paired = serial;
        }
        match (serial, before) {
            (Some(0), None) => {
                tracing::debug!("Xwayland gave a surface the serial 0, which pairs nothing");
                None
            }
            (Some(serial), None) => Some(SerialApplied { server, serial }),
            (Some(serial), Some(before)) if serial != before => {
                tracing::debug!("Xwayland gave a paired surface a second serial; it is ignored");
                None
            }
            _ => None,
        }
    }

    /// The boundary: `surface`, which had Xwayland's role, is destroyed, and its record with it.
    pub(crate) fn destroyed(&mut self, surface: &ObjectId) {
        self.0.remove(surface);
    }
}
