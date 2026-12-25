//! The clipboard and the primary selection: `wl_data_device`, the primary selection
//! (`zwp_primary_selection_device_manager_v1`) and `ext-data-control-v1`, Yuna's own.
//!
//! Each seat has its own two selections ([`SeatSelections`]), which follow its keyboard focus: a
//! client is offered them just before its `enter` ([`State::give_selections_to`]). The client with
//! the focus may set them, and another that answers an action of the user's no earlier than
//! the last copy's ([`State::action_answered`]). A client is offered and sets its own seat's alone, so a
//! selection never crosses seats. Between Wayland clients, Yuna never touches the data they pass
//! each other: a reader's pipe goes to the source's client, and a selection lasts as long as its
//! source. A data-control client reads and sets its own seat's selections without the focus.
//!
//! A selection has one owner at a time ([`SelectionOwner`]): a Wayland client's source, or one of
//! the two Yuna holds it for. For an X11 client of the seat ([`X11Offer`]), Yuna offers the
//! owner's MIME types, and each read goes, with the reader's pipe, to the seat's X11 window
//! manager, which writes the data on its own thread (`xwayland/selections.rs`). For an agent,
//! through MCP's `clipboard set`, it offers text as [`AGENT_MIME_TYPES`] and writes it into each
//! reader's pipe itself (`writes.rs`). It also reads a seat's selection for MCP's `clipboard
//! get`, whoever owns it, as a client's paste would ([`SelectionRead`]).
//!
//! X11 is told of what Wayland's side sets, a client or an agent, and of a source that goes
//! ([`State::set_selection_on_wayland`]); the flow between X11 and Wayland is
//! `xwayland/bridge.rs`'s, step by step.
//!
//! The parts:
//! - this file: who owns each selection, which devices are told, and the reads;
//! - `protocol.rs`: the three protocols' objects, a source's bounds and a client's devices';
//! - `drag.rs`: the data of a drag, which `wl_data_device` carries too; its grab is `input.rs`'s;
//! - `writes.rs`: Yuna's writes of an agent's text.

mod drag;
mod protocol;
mod writes;

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use rustix::fs::{OFlags, fcntl_setfl};
use rustix::pipe::{PipeFlags, pipe_with};
use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DisplayHandle, Resource};
use yuna_types::SeatId;

use crate::sent_actions::ActionNumber;
use crate::state::State;
use crate::xwayland::{MAX_MIME_TYPE_BYTES, MAX_MIME_TYPES, Selection, TransferEnd, WaylandReader};

pub(crate) use drag::{DragOffer, DragSource};
use protocol::{ClientSource, Device};
use writes::Writes;
pub use writes::{CLIPBOARD_TIMEOUT, MAX_CLIPBOARD_WRITES};

/// The MIME types an agent's text is offered as, UTF-8 under each: what Wayland programs paste
/// text as; X11 is offered `UTF8_STRING`, `STRING` and `TEXT` from them.
pub(crate) const AGENT_MIME_TYPES: [&str; 3] =
    ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];

/// How many selection devices, of the three protocols together, a client may have on its seat. A
/// program makes one of each; one that binds them again, a library beside its toolkit, a few
/// more. Each costs an offer and its MIME types at every selection its client is told, so one
/// past them is inert: told nothing, and its requests set nothing.
const MAX_DEVICES_PER_CLIENT: usize = 8;

/// Every seat's selections, and Yuna's writes of agents' text.
pub(crate) struct Selections {
    /// The seats with a device or a selection; a removed seat has none.
    seats: HashMap<SeatId, SeatSelections>,
    /// The selections replaced since the last round's end, each once.
    replaced: Vec<Replaced>,
    writes: Writes,
}

/// A selection replaced in the current round: its devices were told the first time at once.
struct Replaced {
    seat: SeatId,
    selection: Selection,
    /// It was replaced again since: they are told what it is at the round's end.
    again: bool,
}

/// A seat's selections, and the devices told of them.
#[derive(Default)]
struct SeatSelections {
    clipboard: SeatSelection,
    primary: SeatSelection,
    /// The client of the surface with the seat's keyboard: it is told the selections, and may
    /// always set them.
    focused: Option<Client>,
    /// Each client's devices on the seat, [`MAX_DEVICES_PER_CLIENT`] at most, in the order it
    /// made them; a client without any has no entry.
    devices: HashMap<ClientId, Vec<Device>>,
}

/// One of a seat's selections.
#[derive(Default)]
struct SeatSelection {
    owner: Option<SelectionOwner>,
    /// Counts each change Wayland's side made, a client or an agent, and each source of theirs
    /// that went: what tells X11's manager a selection newer than the one it knew.
    wayland_serial: u64,
    /// The latest of the user's actions it was set in answer to: only a client with the
    /// keyboard sets another in answer to an earlier one.
    action: ActionNumber,
}

/// Who a seat's selection is from. Each offer a client is given keeps a copy, and still reads
/// from that owner once another replaced it.
#[derive(Debug, Clone)]
pub(crate) enum SelectionOwner {
    /// A Wayland client's source.
    Client(ClientSource),
    /// An X11 client of the seat, offering `mime_types`: a read goes to its manager.
    X11 {
        offer: X11Offer,
        mime_types: Arc<[String]>,
    },
    /// An agent, through MCP's `clipboard set`, its text offered as [`AGENT_MIME_TYPES`]: Yuna
    /// writes it to each reader.
    Agent(Arc<[u8]>),
}

/// A seat's selection Yuna holds for an X11 owner: X11's `selection` of Xwayland `server`, whose
/// manager saw its owner `owner`-th. A Wayland client's read of it goes to that manager, which
/// reads that owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct X11Offer {
    pub server: u64,
    pub selection: Selection,
    pub owner: u64,
}

/// A seat's selection as Wayland's side last set it, for X11.
#[derive(Debug, Clone)]
pub(crate) struct WaylandSelection {
    /// Counts each change ([`SeatSelection`]).
    pub serial: u64,
    /// The MIME types a client or an agent offers, as [`for_x11`] keeps them; none once it was
    /// cleared, replaced by an X11 owner's, or its source is gone.
    pub mime_types: Option<Vec<String>>,
}

/// What reading a seat's selection gives MCP's `clipboard get`.
#[derive(Debug)]
pub(crate) enum SelectionRead {
    /// Nothing: the selection turned out empty, its source gone, or it lacks the type.
    Empty,
    /// An agent's text, which Yuna holds whole.
    Held(Arc<[u8]>),
    /// The read end of a pipe, non-blocking, that a client writes into, then closes: whether it
    /// wrote all it had, Wayland has no way to say.
    Client(OwnedFd),
    /// The read end of a pipe, non-blocking, that an X11 owner's manager writes into, then
    /// closes; and how the transfer ended, told before the pipe closes, unless the manager itself
    /// ended.
    X11(OwnedFd, Receiver<TransferEnd>),
}

impl SelectionOwner {
    /// Calls `each` with every MIME type offered, in order.
    fn each_mime_type(&self, each: impl FnMut(&str)) {
        match self {
            SelectionOwner::Client(source) => source.each_mime_type(each),
            SelectionOwner::X11 { mime_types, .. } => {
                mime_types.iter().map(String::as_str).for_each(each);
            }
            SelectionOwner::Agent(_) => AGENT_MIME_TYPES.into_iter().for_each(each),
        }
    }

    fn offers(&self, mime_type: &str) -> bool {
        match self {
            SelectionOwner::Client(source) => source.offers(mime_type),
            SelectionOwner::X11 { mime_types, .. } => mime_types.iter().any(|m| m == mime_type),
            SelectionOwner::Agent(_) => AGENT_MIME_TYPES.contains(&mime_type),
        }
    }

    /// Whether `other` is the same client's source: setting it again changes nothing.
    fn is_same_source(&self, other: &SelectionOwner) -> bool {
        matches!((self, other), (SelectionOwner::Client(a), SelectionOwner::Client(b)) if a == b)
    }
}

impl SeatSelections {
    fn selection(&self, selection: Selection) -> &SeatSelection {
        match selection {
            Selection::Clipboard => &self.clipboard,
            Selection::Primary => &self.primary,
        }
    }

    fn selection_mut(&mut self, selection: Selection) -> &mut SeatSelection {
        match selection {
            Selection::Clipboard => &mut self.clipboard,
            Selection::Primary => &mut self.primary,
        }
    }

    fn has_focus(&self, client: &ClientId) -> bool {
        self.focused.as_ref().is_some_and(|f| f.id() == *client)
    }

    /// The devices of `client`, none if it has none.
    fn devices_of(&self, client: &ClientId) -> &[Device] {
        self.devices.get(client).map_or(&[], Vec::as_slice)
    }

    /// Tells `client`'s devices the seat's `selection`: those that follow the focus, or the
    /// data-control ones, which do not.
    fn tell(
        &self,
        display: &DisplayHandle,
        client: &ClientId,
        selection: Selection,
        following_focus: bool,
    ) {
        let owner = self.selection(selection).owner.as_ref();
        for device in self.devices_of(client) {
            if device.follows_focus() == following_focus {
                device.tell(display, selection, owner);
            }
        }
    }
}

impl Selections {
    /// Creates the three protocols' globals.
    pub(crate) fn new(display: &DisplayHandle) -> Selections {
        protocol::manager_globals(display);
        Selections {
            seats: HashMap::new(),
            replaced: Vec::new(),
            writes: Writes::default(),
        }
    }

    /// `seat`'s `selection` as Wayland's side last set it, if it ever did.
    pub(crate) fn set_on_wayland(
        &self,
        seat: SeatId,
        selection: Selection,
    ) -> Option<WaylandSelection> {
        let selection = self.seats.get(&seat)?.selection(selection);
        if selection.wayland_serial == 0 {
            return None;
        }
        let mime_types = match &selection.owner {
            Some(owner @ (SelectionOwner::Client(_) | SelectionOwner::Agent(_))) => {
                Some(for_x11(owner))
            }
            Some(SelectionOwner::X11 { .. }) | None => None,
        };
        Some(WaylandSelection {
            serial: selection.wayland_serial,
            mime_types,
        })
    }

    /// The owner of `seat`'s `selection`, if it has one.
    fn owner(&self, seat: SeatId, selection: Selection) -> Option<&SelectionOwner> {
        self.seats.get(&seat)?.selection(selection).owner.as_ref()
    }
}

/// The MIME types of `owner` X11 is offered: the first [`MAX_MIME_TYPES`], those no longer than
/// [`MAX_MIME_TYPE_BYTES`].
fn for_x11(owner: &SelectionOwner) -> Vec<String> {
    let mut kept = MimeTypesForX11::default();
    owner.each_mime_type(|mime_type| kept.add(mime_type));
    kept.0
}

/// The MIME types X11 is offered, gathered one at a time: the first [`MAX_MIME_TYPES`], those no
/// longer than [`MAX_MIME_TYPE_BYTES`].
#[derive(Default)]
pub(crate) struct MimeTypesForX11(pub Vec<String>);

impl MimeTypesForX11 {
    pub(crate) fn add(&mut self, mime_type: &str) {
        if self.0.len() < MAX_MIME_TYPES && mime_type.len() <= MAX_MIME_TYPE_BYTES {
            self.0.push(mime_type.to_owned());
        }
    }
}

/// A new pipe for a read of a selection: its read end, non-blocking, and its write end, for the
/// source, blocking, as a client writes it. None when no pipe can be made.
pub(crate) fn reader_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let made = pipe_with(PipeFlags::CLOEXEC)
        .and_then(|(read, write)| fcntl_setfl(&read, OFlags::NONBLOCK).map(|()| (read, write)));
    match made {
        Ok(ends) => Some(ends),
        Err(error) => {
            tracing::warn!(%error, "no pipe for a read of a selection: it is refused");
            None
        }
    }
}

impl State {
    /// `seat`'s selections, made at the first need; none once the seat is removed.
    fn seat_selections(&mut self, seat: SeatId) -> Option<&mut SeatSelections> {
        self.seat(seat)?;
        Some(self.selections.seats.entry(seat).or_default())
    }

    /// Offers `seat`'s clipboard and primary selection to the client of `focused`, the surface
    /// about to get the seat's keyboard focus; with none, to no client. A client that gets them
    /// is told what they hold, and may set them from now on; the one that loses them may then
    /// only answer a later action of the user's ([`State::action_answered`]).
    pub(crate) fn give_selections_to(&mut self, seat: SeatId, focused: Option<&WlSurface>) {
        let client = focused.and_then(Resource::client);
        let Some(selections) = self.seat_selections(seat) else {
            return;
        };
        if selections.focused == client {
            return;
        }
        selections.focused = client.clone();
        if let Some(client) = client {
            for selection in Selection::BOTH {
                self.tell_client(seat, &client.id(), selection, true);
            }
        }
    }

    /// The action of the user's that `client` answers when it sets `seat`'s `selection`, or
    /// clears it, naming `serial`; none when it may not
    /// ([ADR-0219](../../../../docs/adr/0219-who-sets-a-selection-the-keyboard-or-a-later-action.md)).
    /// The client with the keyboard always may: the action it names, or, for one that has none
    /// to name, the seat's last. Another may only answer an action the seat did send it, no
    /// earlier than the one the selection was set for. A menu without the keyboard copies so, and
    /// a program left behind never undoes a newer copy.
    fn action_answered(
        &self,
        seat: SeatId,
        client: &ClientId,
        selection: Selection,
        serial: u32,
    ) -> Option<ActionNumber> {
        let sent = &self.seat(seat)?.sent_actions;
        let selections = self.selections.seats.get(&seat)?;
        let named = sent.number_of(serial, client);
        if selections.has_focus(client) {
            return Some(named.unwrap_or(sent.latest()));
        }
        named.filter(|&action| action >= selections.selection(selection).action)
    }

    /// Notes that `seat`'s `selection` is set in answer to `action`; with none, by an agent, an
    /// X11 owner or a data-control client, which name no action: to the seat's last.
    fn note_answer(&mut self, seat: SeatId, selection: Selection, action: Option<ActionNumber>) {
        let latest = self.seat(seat).map_or(0, |data| data.sent_actions.latest());
        if let Some(selections) = self.seat_selections(seat) {
            let held = selections.selection_mut(selection);
            held.action = held.action.max(action.unwrap_or(latest));
        }
    }

    /// Tells `client`'s devices of `seat` its `selection` ([`SeatSelections::tell`]).
    fn tell_client(
        &self,
        seat: SeatId,
        client: &ClientId,
        selection: Selection,
        following_focus: bool,
    ) {
        if let Some(selections) = self.selections.seats.get(&seat) {
            selections.tell(&self.display_handle, client, selection, following_focus);
        }
    }

    /// Makes `mime_types` `seat`'s `selection`, held by Yuna for an X11 owner: a client that
    /// reads it is answered by the owner's manager. A client's selection it replaces is
    /// cancelled, as when another client sets one. X11 already knows.
    pub(crate) fn hold_x11_selection(
        &mut self,
        seat: SeatId,
        selection: Selection,
        mime_types: Vec<String>,
        offer: X11Offer,
    ) {
        let owner = SelectionOwner::X11 {
            offer,
            mime_types: mime_types.into(),
        };
        self.note_answer(seat, selection, None);
        self.replace_selection(seat, selection, Some(owner));
    }

    /// Empties `seat`'s `selection`, whoever owns it, for X11's side: its owner went, or offers
    /// no MIME type. A client's selection is cancelled. X11 already knows.
    pub(crate) fn clear_selection_from_x11(&mut self, seat: SeatId, selection: Selection) {
        self.replace_selection(seat, selection, None);
    }

    /// Makes `text` `seat`'s `selection`, held by Yuna for an agent, offered as
    /// [`AGENT_MIME_TYPES`], until a client or X11 sets another, or an agent clears it. A
    /// client's selection it replaces is cancelled; X11 is offered it at the round's end.
    pub(crate) fn hold_agent_selection(
        &mut self,
        seat: SeatId,
        selection: Selection,
        text: Arc<[u8]>,
    ) {
        self.note_answer(seat, selection, None);
        self.set_selection_on_wayland(seat, selection, Some(SelectionOwner::Agent(text)));
    }

    /// Empties `seat`'s `selection` for an agent, whoever owns it: a client's is cancelled, and
    /// X11 is told at the round's end, the manager releasing the X11 selection it holds for
    /// Wayland; an X11 owner loses it in X11 too.
    pub(crate) fn clear_selection_for_agent(&mut self, seat: SeatId, selection: Selection) {
        self.note_answer(seat, selection, None);
        self.set_selection_on_wayland(seat, selection, None);
    }

    /// Wayland's side sets `seat`'s `selection`, a client or an agent, or clears it, or its
    /// source is gone: X11 is told at the round's end, and an X11 owner whose selection is
    /// cleared loses it.
    fn set_selection_on_wayland(
        &mut self,
        seat: SeatId,
        selection: Selection,
        owner: Option<SelectionOwner>,
    ) {
        let cleared = match self.selection_owner(seat, selection) {
            Some(SelectionOwner::X11 { offer, .. }) if owner.is_none() => Some(*offer),
            _ => None,
        };
        if !self.replace_selection(seat, selection, owner) {
            return;
        }
        if let Some(offer) = cleared {
            self.x11_disown_selection(offer);
        }
        if let Some(selections) = self.seat_selections(seat) {
            selections.selection_mut(selection).wayland_serial += 1;
        }
        self.x11_wayland_selection_changed(seat, selection);
    }

    /// Gives `seat`'s `selection` to `owner`, or to none: the client whose source it replaces is
    /// told it is cancelled, and the client with the focus and the data-control clients are told
    /// the new one, at once the first time in a round, then at its end. False when nothing changes, and no one is told anything: the same source set
    /// again, or an empty selection cleared.
    fn replace_selection(
        &mut self,
        seat: SeatId,
        selection: Selection,
        owner: Option<SelectionOwner>,
    ) -> bool {
        let Some(selections) = self.seat_selections(seat) else {
            return false;
        };
        let current = &mut selections.selection_mut(selection).owner;
        let unchanged = match (&*current, &owner) {
            (None, None) => true,
            (Some(before), Some(after)) => before.is_same_source(after),
            _ => false,
        };
        if unchanged {
            return false;
        }
        if let Some(SelectionOwner::Client(source)) = std::mem::replace(current, owner) {
            source.cancelled();
        }
        let replaced = &mut self.selections.replaced;
        match replaced
            .iter_mut()
            .find(|r| r.seat == seat && r.selection == selection)
        {
            Some(replaced) => replaced.again = true,
            None => {
                replaced.push(Replaced {
                    seat,
                    selection,
                    again: false,
                });
                self.tell_selection(seat, selection);
            }
        }
        true
    }

    /// At the round's end, tells the selections replaced more than once in it, as they are now.
    /// A client that sets one after another has the others told twice a round at most: they read
    /// between two rounds, and it fills no buffer of theirs.
    pub(crate) fn tell_selections_replaced_again(&mut self) {
        for replaced in std::mem::take(&mut self.selections.replaced) {
            if replaced.again {
                self.tell_selection(replaced.seat, replaced.selection);
            }
        }
    }

    /// Tells `seat`'s `selection` to the client with the focus and to the data-control clients.
    fn tell_selection(&self, seat: SeatId, selection: Selection) {
        let display = &self.display_handle;
        let Some(selections) = self.selections.seats.get(&seat) else {
            return;
        };
        for client in selections.devices.keys() {
            selections.tell(display, client, selection, false);
        }
        if let Some(focused) = &selections.focused {
            selections.tell(display, &focused.id(), selection, true);
        }
    }

    /// The owner of `seat`'s `selection`, if it has one.
    pub(crate) fn selection_owner(
        &self,
        seat: SeatId,
        selection: Selection,
    ) -> Option<&SelectionOwner> {
        self.selections.owner(seat, selection)
    }

    /// The MIME types `seat`'s `selection` offers, none when it is empty: a client's first
    /// [`MAX_MIME_TYPES`] of [`MAX_MIME_TYPE_BYTES`] at most, as X11 is offered them.
    pub(crate) fn selection_mime_types(&self, seat: SeatId, selection: Selection) -> Vec<String> {
        self.selection_owner(seat, selection)
            .map(for_x11)
            .unwrap_or_default()
    }

    /// Reads `seat`'s `selection` as `mime_type`, one of its types, as a Wayland client's paste
    /// would, for MCP: an agent's text whole; an X11 owner's through its manager, and a client's
    /// from the client, each into a new pipe whose read end it gives. Refused when no pipe can be
    /// made.
    pub(crate) fn read_selection(
        &mut self,
        seat: SeatId,
        selection: Selection,
        mime_type: String,
    ) -> Result<SelectionRead, crate::Error> {
        let owner = match self.selection_owner(seat, selection) {
            None => return Ok(SelectionRead::Empty),
            Some(SelectionOwner::Agent(text)) => return Ok(SelectionRead::Held(text.clone())),
            Some(owner) if !owner.offers(&mime_type) => return Ok(SelectionRead::Empty),
            Some(owner) => owner.clone(),
        };
        let (read, write) = reader_pipe().ok_or_else(|| {
            crate::Error::Refused("no pipe can be made to read the selection".into())
        })?;
        if let SelectionOwner::X11 { offer, .. } = owner {
            let (reader, end) = WaylandReader::told(write);
            self.x11_send_selection(offer, mime_type, reader);
            return Ok(SelectionRead::X11(read, end));
        }
        self.send_selection(seat, &owner, mime_type, write);
        Ok(SelectionRead::Client(read))
    }

    /// Reads `seat`'s `selection`, as Wayland's side set it, as `mime_type`, for X11: the read
    /// end, non-blocking, of a new pipe its source writes into, a client or Yuna for an agent;
    /// none when no such selection is there, it lacks the type, Yuna writes
    /// [`MAX_CLIPBOARD_WRITES`] of it already, or no pipe can be made.
    pub(crate) fn read_wayland_selection(
        &mut self,
        seat: SeatId,
        selection: Selection,
        mime_type: String,
    ) -> Option<OwnedFd> {
        let owner = self
            .selection_owner(seat, selection)
            .filter(|owner| !matches!(owner, SelectionOwner::X11 { .. }))
            .filter(|owner| owner.offers(&mime_type))?
            .clone();
        let (read, write) = reader_pipe()?;
        self.send_selection(seat, &owner, mime_type, write)
            .then_some(read)
    }

    /// Has `owner`, an owner of a selection of `seat`, write it as `mime_type`, a type it
    /// offers, into `pipe`: its client is asked, its X11 manager is, or Yuna writes the agent's
    /// text. False when it is refused, and `pipe` dropped.
    fn send_selection(
        &mut self,
        seat: SeatId,
        owner: &SelectionOwner,
        mime_type: String,
        pipe: OwnedFd,
    ) -> bool {
        match owner {
            SelectionOwner::Client(source) => {
                source.send(mime_type, &pipe);
                true
            }
            SelectionOwner::X11 { offer, .. } => {
                self.x11_send_selection(*offer, mime_type, WaylandReader::of_client(pipe));
                true
            }
            SelectionOwner::Agent(text) => self.write_agent_selection(seat, pipe, text.clone()),
        }
    }

    /// Empties `seat`'s selections, which is being removed, and forgets them and its devices: a
    /// client's is cancelled, and Yuna's writes to its readers end at the round's end. Its
    /// Xwayland is gone: X11 is not told.
    pub(crate) fn forget_seat_selections(&mut self, seat: SeatId) {
        for selection in Selection::BOTH {
            self.replace_selection(seat, selection, None);
        }
        self.selections.seats.remove(&seat);
        self.selections.writes.forget_seat(seat);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::xwayland::Selection;
    use crate::{Compositor, Config};

    /// A seat removed while it holds an agent's text keeps none of it.
    #[test]
    fn a_removed_seat_keeps_none_of_an_agents_text() {
        let mut compositor = Compositor::new(Config {
            outputs: Vec::new(),
            listen: false,
            announce_owner_seat: false,
            ..Config::default()
        })
        .expect("the compositor starts");
        let seat = compositor.add_seat().expect("a seat");
        let text: Arc<[u8]> = Arc::from(&b"Yuna"[..]);
        for selection in Selection::BOTH {
            compositor.hold_agent_selection(seat, selection, text.clone());
        }
        assert_eq!(Arc::strong_count(&text), 3, "held as both selections");
        compositor.remove_seat(seat).expect("the seat is removed");
        assert_eq!(Arc::strong_count(&text), 1, "the test's own alone");
    }
}
