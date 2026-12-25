//! Text fields through `text-input-v3`, Yuna's own, with Yuna as the input method of every
//! agent's seat
//! ([ADR-0043](../../../docs/adr/0043-text-input-and-the-rest-of-slimeengines-examples.md)).
//!
//! A client's text field asks for an input method through `text-input-v3`. No input method
//! program runs in `yuna mcp`: Yuna is the input method of each agent's seat itself. A text field
//! is entered when its surface takes its seat's keyboard, or as it is made if its client has the
//! keyboard already, and left when the keyboard leaves; once its client enables it, Yuna may send
//! it text composed, shown in the field until replaced, and text committed, which the field takes
//! as typed. One field is enabled at a time on a seat: another's `enable` is left until the first
//! is disabled, as the protocol asks. The owner's seat has no input method: a real one comes with
//! the desktop, and until then its clients' text fields are never entered.
//!
//! What a field tells of itself, the text around its cursor, its cursor's rectangle and its
//! content type, is read by nothing in Yuna, and kept nowhere.
//!
//! `input.rs` decides what is typed through a text field, `frames.rs` when the keyboard moves.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::{
    self, ZwpTextInputManagerV3,
};
use wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{self, ZwpTextInputV3};
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use yuna_types::SeatId;

use crate::Error;
use crate::frame_record::InputKind;
use crate::locks::lock;
use crate::seats::{seat_of_client, seat_of_wl_seat};
use crate::state::State;

/// The most bytes of text sent in one event, so that a message stays under libwayland's 4,096
/// bytes: longer text is committed in pieces, and longer text composed is refused.
pub const MAX_TEXT_BYTES: usize = 4000;

/// How many text fields a client may have on its seat. A program makes one, for all the fields it
/// draws; a toolkit beside another, one each. Every one is told when the keyboard comes and goes,
/// so one past them is inert, never entered.
const MAX_TEXT_FIELDS_PER_CLIENT: usize = 32;

/// The text fields of the seats Yuna is the input method of, the agents': a field of another
/// seat is never entered, and not kept.
#[derive(Default)]
pub(crate) struct TextFields {
    seats: HashMap<SeatId, SeatTextFields>,
}

#[derive(Default)]
struct SeatTextFields {
    /// The surface with the seat's keyboard, whose client's fields are entered.
    focus: Option<WlSurface>,
    /// The field enabled there.
    enabled: Option<ZwpTextInputV3>,
    /// Each client's fields, [`MAX_TEXT_FIELDS_PER_CLIENT`] at most; a client without any has no
    /// entry.
    fields: HashMap<ClientId, Vec<ZwpTextInputV3>>,
}

/// The manager's and its global's data.
pub(crate) struct Manager;

/// A text field's data.
pub(crate) struct TextField {
    /// The seat it is kept for; none for a field never entered.
    seat: Option<SeatId>,
    state: Mutex<FieldState>,
}

#[derive(Debug, Default)]
struct FieldState {
    /// How many times its client committed: the serial Yuna's `done` names, so that the client
    /// knows which of its states Yuna saw.
    commits: u32,
    /// What its next commit does, asked since the last: enable the field, or disable it.
    enable: Option<bool>,
}

impl TextField {
    fn lock(&self) -> MutexGuard<'_, FieldState> {
        lock(&self.state)
    }
}

/// Creates the `zwp_text_input_manager_v3` global, offered to every client.
pub(crate) fn manager_global(display: &DisplayHandle) {
    display.create_global::<State, ZwpTextInputManagerV3, _>(1, Manager);
}

impl SeatTextFields {
    /// The surface with the keyboard, while it is there.
    fn focus(&self) -> Option<&WlSurface> {
        self.focus.as_ref().filter(|surface| surface.is_alive())
    }

    /// The surface with the keyboard, if it is `client`'s.
    fn focus_of(&self, client: &ClientId) -> Option<&WlSurface> {
        self.focus()
            .filter(|surface| surface.client().is_some_and(|c| c.id() == *client))
    }

    /// The fields of the client with the keyboard, and the surface that has it.
    fn focused_fields(&self) -> Option<(&WlSurface, &[ZwpTextInputV3])> {
        let surface = self.focus()?;
        let fields = self.fields.get(&surface.client()?.id())?;
        Some((surface, fields))
    }

    /// The keyboard leaves the surface that has it, or that surface is gone: its client's fields
    /// are left, and none is enabled.
    fn leave(&mut self) {
        self.enabled = None;
        if let Some((surface, fields)) = self.focused_fields() {
            for field in fields {
                field.leave(surface);
            }
        }
        self.focus = None;
    }

    /// The keyboard is on `surface`: its client's fields are entered, each starting from none of
    /// what it asked before.
    fn enter(&mut self, surface: Option<WlSurface>) {
        self.focus = surface;
        if let Some((surface, fields)) = self.focused_fields() {
            for field in fields {
                if let Some(data) = field.data::<TextField>() {
                    data.lock().enable = None;
                }
                field.enter(surface);
            }
        }
    }

    /// Applies what `field`'s client asked since its last commit.
    fn apply(&mut self, field: &ZwpTextInputV3, enable: Option<bool>) {
        let another = self
            .enabled
            .as_ref()
            .is_some_and(|enabled| enabled != field);
        match enable {
            Some(asked) if another => {
                tracing::debug!(
                    asked,
                    "a text field is left: another is enabled on its seat"
                );
            }
            Some(true) => self.enabled = Some(field.clone()),
            Some(false) => self.enabled = None,
            None => {}
        }
    }
}

impl State {
    /// Makes Yuna the input method of agent seat `seat`, before any client has its keyboard.
    pub(crate) fn act_as_input_method(&mut self, seat: SeatId) {
        self.text_fields.seats.entry(seat).or_default();
    }

    /// Forgets the text fields of `seat`, which is being removed.
    pub(crate) fn forget_seat_text_fields(&mut self, seat: SeatId) {
        self.text_fields.seats.remove(&seat);
    }

    /// The surface `seat`'s text fields were last told the keyboard is on, while it is there.
    pub(crate) fn text_fields_focus(&self, seat: SeatId) -> Option<&WlSurface> {
        self.text_fields.seats.get(&seat)?.focus()
    }

    /// `seat`'s keyboard is about to leave the surface it is on: its text fields are left.
    pub(crate) fn leave_text_fields(&mut self, seat: SeatId) {
        if let Some(fields) = self.text_fields.seats.get_mut(&seat) {
            fields.leave();
        }
    }

    /// `seat`'s keyboard is on `surface` now, or on none: its client's text fields are entered.
    pub(crate) fn enter_text_fields(&mut self, seat: SeatId, surface: Option<WlSurface>) {
        if let Some(fields) = self.text_fields.seats.get_mut(&seat) {
            fields.enter(surface);
        }
    }

    /// The text field enabled where `seat`'s keyboard is, if any.
    fn enabled_text_field(&self, seat: SeatId) -> Option<&ZwpTextInputV3> {
        let fields = self.text_fields.seats.get(&seat)?;
        fields.focus()?;
        fields.enabled.as_ref()
    }

    /// Whether a text field is enabled where `seat`'s keyboard is.
    pub(crate) fn text_field_enabled(&self, seat: SeatId) -> bool {
        self.enabled_text_field(seat).is_some()
    }

    /// Gives the text field enabled where `seat`'s keyboard is `text` as committed, replacing
    /// any text being composed, in pieces of [`MAX_TEXT_BYTES`] at most. Refused when no text
    /// field is enabled there, and for a NUL.
    pub(crate) fn commit_text(&mut self, seat: SeatId, text: &str) -> Result<(), Error> {
        refuse_nul(text)?;
        let mut rest = text;
        while !rest.is_empty() {
            let mut end = rest.len().min(MAX_TEXT_BYTES);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (piece, after) = rest.split_at(end);
            self.send_to_text_field(seat, |field| field.commit_string(Some(piece.to_owned())))?;
            // Each piece written out before the next, so that a long text never grows the
            // client's buffer past one piece (ADR-0147).
            self.flush_clients();
            rest = after;
        }
        Ok(())
    }

    /// Shows `text` as being composed in the text field enabled where agent seat `seat`'s
    /// keyboard is, its cursor at its end; empty text clears it. Refused on the owner's seat,
    /// when no text field is enabled there, for a NUL, and past [`MAX_TEXT_BYTES`].
    pub(crate) fn compose_text(&mut self, seat: SeatId, text: &str) -> Result<(), Error> {
        self.agent_pointer(seat)?;
        refuse_nul(text)?;
        if text.len() > MAX_TEXT_BYTES {
            return Err(Error::Refused(format!(
                "text composed holds {MAX_TEXT_BYTES} bytes at most"
            )));
        }
        let end = i32::try_from(text.len()).unwrap_or(i32::MAX);
        self.send_to_text_field(seat, |field| {
            if !text.is_empty() {
                field.preedit_string(Some(text.to_owned()), end, end);
            }
        })
    }

    /// Sends `events` to the enabled text field of `seat`, then `done`, which applies them: a
    /// `done` without a preedit string clears the one shown.
    fn send_to_text_field(
        &mut self,
        seat: SeatId,
        events: impl Fn(&ZwpTextInputV3),
    ) -> Result<(), Error> {
        let Some(field) = self.enabled_text_field(seat) else {
            return Err(Error::Refused(
                "no text field is enabled where the keyboard is".to_owned(),
            ));
        };
        events(field);
        let commits = field
            .data::<TextField>()
            .map_or(0, |data| data.lock().commits);
        field.done(commits);
        self.record_input(seat, InputKind::Text);
        Ok(())
    }
}

/// Refuses text holding a NUL, which a Wayland string cannot carry: libwayland's strings end at
/// the first one, and wayland-rs panics on it.
fn refuse_nul(text: &str) -> Result<(), Error> {
    if text.contains('\0') {
        return Err(Error::Refused(
            "text may not hold a NUL character".to_owned(),
        ));
    }
    Ok(())
}

impl GlobalDispatch<ZwpTextInputManagerV3, Manager> for State {
    fn bind(
        _state: &mut State,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpTextInputManagerV3>,
        _global: &Manager,
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, Manager);
    }
}

impl Dispatch<ZwpTextInputManagerV3, Manager> for State {
    fn request(
        state: &mut State,
        client: &Client,
        _manager: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        _data: &Manager,
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        let zwp_text_input_manager_v3::Request::GetTextInput { id, seat } = request else {
            return;
        };
        let seat = state.seat_of_new_text_field(client, seat_of_wl_seat(&seat));
        let client = client.id();
        let field = data_init.init(
            id,
            TextField {
                seat,
                state: Mutex::default(),
            },
        );
        let Some(fields) = seat.and_then(|seat| state.text_fields.seats.get_mut(&seat)) else {
            return;
        };
        if let Some(surface) = fields.focus_of(&client) {
            field.enter(surface);
        }
        fields.fields.entry(client).or_default().push(field);
    }
}

impl State {
    /// The seat a new text field of `client`, asked for `seat`, is kept for: its client's own,
    /// if Yuna is its input method and the client is within its bound.
    fn seat_of_new_text_field(&self, client: &Client, seat: Option<SeatId>) -> Option<SeatId> {
        let seat = seat.filter(|&seat| seat_of_client(client) == seat)?;
        let fields = self.text_fields.seats.get(&seat)?;
        let count = fields.fields.get(&client.id()).map_or(0, Vec::len);
        if count >= MAX_TEXT_FIELDS_PER_CLIENT {
            tracing::debug!("a text field is inert: its client has too many");
            return None;
        }
        Some(seat)
    }
}

impl Dispatch<ZwpTextInputV3, TextField> for State {
    fn request(
        state: &mut State,
        client: &Client,
        field: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        data: &TextField,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use zwp_text_input_v3::Request;
        let enable = {
            let mut pending = data.lock();
            match request {
                Request::Enable => {
                    pending.enable = Some(true);
                    return;
                }
                Request::Disable => {
                    pending.enable = Some(false);
                    return;
                }
                Request::Commit => {
                    pending.commits = pending.commits.wrapping_add(1);
                    pending.enable.take()
                }
                // What the field tells of itself: nothing in Yuna reads it.
                _ => return,
            }
        };
        let fields = data
            .seat
            .and_then(|seat| state.text_fields.seats.get_mut(&seat));
        // A field whose client does not have the keyboard was left, or never entered: what it
        // asks does not count.
        if let Some(fields) = fields
            && fields.focus_of(&client.id()).is_some()
        {
            fields.apply(field, enable);
        }
    }

    fn destroyed(state: &mut State, client: ClientId, field: &ZwpTextInputV3, data: &TextField) {
        let fields = data
            .seat
            .and_then(|seat| state.text_fields.seats.get_mut(&seat));
        let Some(fields) = fields else {
            return;
        };
        if fields.enabled.as_ref() == Some(field) {
            fields.enabled = None;
        }
        if let Some(of_client) = fields.fields.get_mut(&client) {
            of_client.retain(|known| known != field);
            if of_client.is_empty() {
                fields.fields.remove(&client);
            }
        }
    }
}
