//! The data of a drag: its source ([`DragSource`]), the offer its target is given
//! ([`DragOffer`]), and what the target's client answers. `wl_data_device` carries it as it does
//! the clipboard, so it lives here; who the drag is over, and when it drops, are decided by the
//! pointer's grab (`input.rs`) and by the drags between X11 and Wayland (`xwayland/drags.rs`),
//! which call [`State::drag_enters`], [`State::drag_moves`], [`State::drag_leaves`] and
//! [`State::drag_drops`].
//!
//! A target's client gets one `wl_data_offer` per `wl_data_device` it has: they are one offer,
//! and share what it answered.

use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use wayland_server::backend::ClientId;
use wayland_server::protocol::wl_data_device_manager::DndAction;
use wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_server::protocol::wl_data_source::{self, WlDataSource};
use wayland_server::protocol::wl_surface::WlSurface;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource};
use yuna_types::SeatId;

use super::protocol::{drag_devices, offers_of};
use crate::locks::lock;
use crate::state::State;
use crate::xwayland::X11DragSource;

/// Who a drag is from.
#[derive(Debug, Clone)]
pub(crate) enum DragSource {
    /// A client's source.
    Client(WlDataSource),
    /// A drag within one client, started without a source: only its own surfaces are told of it,
    /// offered nothing. It names the surface it started on.
    Local(WlSurface),
    /// An X11 program's.
    X11(Arc<X11DragSource>),
}

impl DragSource {
    /// Whether it is still there: a client's until it is destroyed, an X11 program's until its
    /// drag ends.
    pub(crate) fn is_alive(&self) -> bool {
        match self {
            DragSource::Client(source) => source.is_alive(),
            DragSource::Local(surface) => surface.is_alive(),
            DragSource::X11(source) => source.is_alive(),
        }
    }

    /// Calls `each` with every MIME type offered, in order; a drag within one client offers
    /// none.
    pub(crate) fn each_mime_type(&self, each: impl FnMut(&str)) {
        match self {
            DragSource::Client(source) => {
                if let Some(offers) = offers_of(source) {
                    offers.each_mime_type(each);
                }
            }
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.each_mime_type(each),
        }
    }

    pub(crate) fn offers(&self, mime_type: &str) -> bool {
        match self {
            DragSource::Client(source) => {
                offers_of(source).is_some_and(|offers| offers.offers(mime_type))
            }
            DragSource::Local(_) => false,
            DragSource::X11(source) => source.offers(mime_type),
        }
    }

    /// The actions offered.
    pub(crate) fn actions(&self) -> DndAction {
        match self {
            // A source older than actions is copied: it knew nothing else.
            DragSource::Client(source)
                if source.version() < wl_data_source::REQ_SET_ACTIONS_SINCE =>
            {
                DndAction::Copy
            }
            DragSource::Client(source) => {
                offers_of(source).map_or(DndAction::empty(), |offers| offers.actions())
            }
            DragSource::Local(_) => DndAction::empty(),
            DragSource::X11(source) => source.actions(),
        }
    }

    /// The target accepts `mime_type`, or nothing.
    pub(crate) fn accepted(&self, mime_type: Option<String>) {
        match self {
            DragSource::Client(source) => source.target(mime_type),
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.accepted(mime_type),
        }
    }

    /// The drag will take `action`, one alone, or none.
    pub(crate) fn action_chosen(&self, action: DndAction) {
        match self {
            DragSource::Client(source) => {
                if source.version() >= wl_data_source::EVT_ACTION_SINCE {
                    source.action(action);
                }
            }
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.action_chosen(action),
        }
    }

    /// Has it written as `mime_type` into `pipe`.
    pub(crate) fn send(&self, mime_type: String, pipe: OwnedFd) {
        match self {
            DragSource::Client(source) => source.send(mime_type, pipe.as_fd()),
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.send(mime_type, pipe),
        }
    }

    /// It was dropped on a target that takes it.
    pub(crate) fn dropped(&self) {
        if let DragSource::Client(source) = self
            && source.version() >= wl_data_source::EVT_DND_DROP_PERFORMED_SINCE
        {
            source.dnd_drop_performed();
        }
    }

    /// No target takes it.
    pub(crate) fn cancelled(&self) {
        match self {
            DragSource::Client(source) => source.cancelled(),
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.cancelled(),
        }
    }

    /// Its target has read all it wants.
    pub(crate) fn finished(&self) {
        match self {
            DragSource::Client(source) => {
                if source.version() >= wl_data_source::EVT_DND_FINISHED_SINCE {
                    source.dnd_finished();
                }
            }
            DragSource::Local(_) => {}
            DragSource::X11(source) => source.finished(),
        }
    }
}

/// What a drag's target is offered, as the drag holds it while it is over that target.
#[derive(Debug)]
pub(crate) struct DragOffer {
    answers: Arc<Answers>,
    /// None for a drag within one client, which is told of it and offered nothing.
    offers: Vec<WlDataOffer>,
    /// The actions the target was last told the source offers.
    told_actions: DndAction,
}

/// What a target's client answered to one offer, which its `wl_data_offer`s share.
#[derive(Debug)]
struct Answers {
    source: DragSource,
    state: Mutex<OfferState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OfferState {
    stage: Stage,
    /// Whether a type offered was accepted last. Until the target answers, true for a client older
    /// than version 3 alone, which may never answer.
    accepted: bool,
    /// The actions the target last said it takes, and the one it prefers.
    taken: (DndAction, DndAction),
    /// The action chosen, one alone, or none.
    action: DndAction,
    /// How many of its `wl_data_offer`s are not destroyed.
    objects: usize,
}

/// How far an offer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The drag is over its target.
    Over,
    /// It was dropped there: the target reads, then finishes.
    Dropped,
    /// The drag left its target, or was dropped there refused: nothing it answers counts.
    Left,
    /// Its target finished.
    Finished,
}

/// A target's `wl_data_offer`'s data.
pub(crate) struct TargetOffer {
    answers: Arc<Answers>,
    /// Its version, which wayland-server forgets once the object is destroyed.
    version: u32,
    /// Whether this object finished: a request on it after that is a protocol error.
    finished: AtomicBool,
}

impl Answers {
    /// Of a drag of `source` that just came over its target.
    fn new(source: &DragSource, accepted: bool) -> Answers {
        Answers {
            source: source.clone(),
            state: Mutex::new(OfferState {
                stage: Stage::Over,
                accepted,
                taken: (DndAction::empty(), DndAction::empty()),
                action: DndAction::empty(),
                objects: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, OfferState> {
        lock(&self.state)
    }

    /// Whether what the target answers still counts: the drag is over it, or dropped there.
    fn counts(&self) -> bool {
        matches!(self.lock().stage, Stage::Over | Stage::Dropped)
    }

    /// Chooses the drag's action again, once either side changed what it offers or takes, and
    /// tells the source if it changed: the new one then.
    fn choose_again(&self) -> Option<DndAction> {
        let chosen = {
            let mut state = self.lock();
            let (actions, preferred) = state.taken;
            let chosen = choose_action(self.source.actions() & actions, preferred);
            (std::mem::replace(&mut state.action, chosen) != chosen).then_some(chosen)
        }?;
        self.source.action_chosen(chosen);
        Some(chosen)
    }

    /// The target finished, or never will: true when the source is to be told.
    fn end(&self) -> bool {
        let mut state = self.lock();
        let dropped = state.stage == Stage::Dropped;
        if dropped {
            state.stage = Stage::Finished;
        }
        dropped
    }
}

impl DragOffer {
    /// Whether a drop now is the target's: it still has its offer, accepts a type, and, from
    /// version 3, an action.
    pub(crate) fn is_accepted(&self) -> bool {
        let state = self.answers.lock();
        let needs_action = self
            .offers
            .iter()
            .any(|offer| offer.version() >= wl_data_offer::REQ_SET_ACTIONS_SINCE);
        state.objects > 0 && state.accepted && (!needs_action || !state.action.is_empty())
    }

    /// The drag left the target, or is dropped there refused: it reads no more, and the source is
    /// told that no action is chosen.
    pub(crate) fn withdraw(&self) {
        self.answers.lock().stage = Stage::Left;
        self.answers.source.action_chosen(DndAction::empty());
    }

    /// The drag is dropped on the target, which takes it: it reads, then finishes.
    pub(crate) fn mark_dropped(&self) {
        self.answers.lock().stage = Stage::Dropped;
    }
}

/// The action a drag takes, among those both sides offer: the target's `preferred` if it is one,
/// else Ask, Copy or Move, the first there is.
fn choose_action(offered: DndAction, preferred: DndAction) -> DndAction {
    [preferred, DndAction::Ask, DndAction::Copy, DndAction::Move]
        .into_iter()
        .find(|&action| !action.is_empty() && offered.contains(action))
        .unwrap_or(DndAction::empty())
}

/// Whether `action` names one action at most.
fn is_one_action(action: DndAction) -> bool {
    action.bits().count_ones() <= 1
}

impl State {
    /// The drag of `source` on `seat` enters `target` at `point` in it: its client is given an
    /// offer; for a drag within one client, one of nothing, which its client is not told. None
    /// when the target is not to be told of the drag: another client's for such a drag, or one
    /// whose client has no device.
    pub(crate) fn drag_enters(
        &mut self,
        seat: SeatId,
        source: &DragSource,
        target: &WlSurface,
        (x, y): (f64, f64),
        serial: u32,
    ) -> Option<DragOffer> {
        if let DragSource::Local(origin) = source {
            if !origin.id().same_client_as(&target.id()) {
                return None;
            }
            for device in drag_devices(self, seat, target) {
                device.enter(serial, target, x, y, None);
            }
            return Some(DragOffer {
                answers: Arc::new(Answers::new(source, false)),
                offers: Vec::new(),
                told_actions: DndAction::empty(),
            });
        }
        let client = target.client()?;
        let may_never_answer = drag_devices(self, seat, target)
            .all(|device| device.version() < wl_data_offer::REQ_SET_ACTIONS_SINCE);
        let answers = Arc::new(Answers::new(source, may_never_answer));
        let told_actions = source.actions();
        let mut offers = Vec::new();
        for device in drag_devices(self, seat, target) {
            let data = TargetOffer {
                answers: answers.clone(),
                version: device.version(),
                finished: AtomicBool::new(false),
            };
            let Ok(offer) = client.create_resource::<WlDataOffer, TargetOffer, State>(
                &self.display_handle,
                device.version(),
                data,
            ) else {
                continue;
            };
            answers.lock().objects += 1;
            device.data_offer(&offer);
            source.each_mime_type(|mime_type| offer.offer(mime_type.to_owned()));
            tell_source_actions(&offer, told_actions);
            device.enter(serial, target, x, y, Some(&offer));
            offers.push(offer);
        }
        (!offers.is_empty()).then_some(DragOffer {
            answers,
            offers,
            told_actions,
        })
    }

    /// The drag moves over `target`, entered with `offer`, to `point` in it. Its source's
    /// actions, if they changed, are told first, and the action chosen among them. A target
    /// entered with none is told nothing, here as when the drag leaves it or drops there.
    pub(crate) fn drag_moves(
        &self,
        seat: SeatId,
        offer: Option<&mut DragOffer>,
        target: &WlSurface,
        (x, y): (f64, f64),
        time: u32,
    ) {
        let Some(offer) = offer else {
            return;
        };
        let actions = offer.answers.source.actions();
        if actions != offer.told_actions {
            offer.told_actions = actions;
            let chosen = offer.answers.choose_again();
            for offer in &offer.offers {
                tell_source_actions(offer, actions);
                if let Some(chosen) = chosen {
                    tell_action(offer, chosen);
                }
            }
        }
        for device in drag_devices(self, seat, target) {
            device.motion(time, x, y);
        }
    }

    /// The drag leaves `target`, entered with `offer`, or ended there.
    pub(crate) fn drag_leaves(&self, seat: SeatId, offer: Option<&DragOffer>, target: &WlSurface) {
        if offer.is_none() {
            return;
        }
        for device in drag_devices(self, seat, target) {
            device.leave();
        }
    }

    /// The drag is dropped on `target`, entered with `offer`: its client is told, unless it takes
    /// no drop ([`DragOffer::is_accepted`]). One within its own client has no one to refuse it.
    pub(crate) fn drag_drops(&self, seat: SeatId, offer: Option<&DragOffer>, target: &WlSurface) {
        if !offer.is_some_and(|offer| offer.offers.is_empty() || offer.is_accepted()) {
            return;
        }
        for device in drag_devices(self, seat, target) {
            device.drop();
        }
    }
}

/// Tells `offer`'s client the actions its source offers, from version 3.
fn tell_source_actions(offer: &WlDataOffer, actions: DndAction) {
    if offer.version() >= wl_data_offer::EVT_SOURCE_ACTIONS_SINCE {
        offer.source_actions(actions);
    }
}

/// Tells `offer`'s client the action chosen, from version 3.
fn tell_action(offer: &WlDataOffer, chosen: DndAction) {
    if offer.version() >= wl_data_offer::EVT_ACTION_SINCE {
        offer.action(chosen);
    }
}

impl TargetOffer {
    /// The target's `actions` and the one it prefers: the drag's action is chosen again, and
    /// both sides told if it changed. False when `preferred` names several: a protocol error.
    fn set_actions(&self, offer: &WlDataOffer, actions: DndAction, preferred: DndAction) -> bool {
        if !is_one_action(preferred) {
            return false;
        }
        self.answers.lock().taken = (actions, preferred);
        if let Some(chosen) = self.answers.choose_again() {
            tell_action(offer, chosen);
        }
        true
    }

    /// The target finished. False, a protocol error, when it accepts no type, no action was
    /// chosen, or this object finished already; before the drop, it is left alone, and it may
    /// finish later.
    fn finish(&self) -> bool {
        let state = *self.answers.lock();
        if state.action.is_empty() || self.finished.load(Ordering::Relaxed) {
            return false;
        }
        if state.stage == Stage::Over {
            tracing::debug!("a drag's target finishes before the drop: left");
            return true;
        }
        if !state.accepted {
            return false;
        }
        self.finished.store(true, Ordering::Relaxed);
        if self.answers.end() {
            self.answers.source.finished();
        }
        true
    }
}

impl Dispatch<WlDataOffer, TargetOffer> for State {
    fn request(
        _state: &mut State,
        _client: &Client,
        offer: &WlDataOffer,
        request: wl_data_offer::Request,
        target: &TargetOffer,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use wl_data_offer::{Error, Request};
        let error = |error, message: &str| offer.post_error(error, message);
        let answers = &target.answers;
        match request {
            Request::Destroy => {}
            Request::Finish => {
                if !target.finish() {
                    error(
                        Error::InvalidFinish,
                        "a drag's offer finished twice, or with no type or action accepted",
                    );
                }
            }
            _ if target.finished.load(Ordering::Relaxed) => {
                error(Error::InvalidFinish, "a request on an offer finished");
            }
            _ if !answers.counts() => {}
            Request::Accept { mime_type, .. } => {
                answers.lock().accepted = mime_type
                    .as_deref()
                    .is_some_and(|mime_type| answers.source.offers(mime_type));
                answers.source.accepted(mime_type);
            }
            Request::Receive { mime_type, fd } => {
                if answers.source.is_alive() && answers.source.offers(&mime_type) {
                    answers.source.send(mime_type, fd);
                }
            }
            Request::SetActions {
                dnd_actions,
                preferred_action,
            } => {
                let actions = dnd_actions.into_result().unwrap_or(DndAction::empty());
                let preferred = preferred_action.into_result().unwrap_or(DndAction::empty());
                if !target.set_actions(offer, actions, preferred) {
                    error(Error::InvalidAction, "more than one action preferred");
                }
            }
            _ => {}
        }
    }

    /// An offer dropped, whose client destroys it or leaves without having finished, ends its
    /// drag: refused, or, before version 3, which has no `finish`, done.
    fn destroyed(
        _state: &mut State,
        _client: ClientId,
        _offer: &WlDataOffer,
        target: &TargetOffer,
    ) {
        let answers = &target.answers;
        let last = {
            let mut state = answers.lock();
            state.objects = state.objects.saturating_sub(1);
            state.objects == 0
        };
        if last && answers.end() {
            if target.version < wl_data_offer::REQ_FINISH_SINCE {
                answers.source.finished();
            } else {
                answers.source.cancelled();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The action chosen is the one the target prefers if both sides offer it, else Ask, Copy,
    /// then Move.
    #[test]
    fn the_preferred_action_is_chosen_if_both_offer_it() {
        let all = DndAction::Copy | DndAction::Move | DndAction::Ask;
        let none = DndAction::empty();
        assert_eq!(choose_action(all, DndAction::Move), DndAction::Move);
        assert_eq!(choose_action(all, none), DndAction::Ask);
        let (copy, moves) = (DndAction::Copy, DndAction::Move);
        assert_eq!(choose_action(copy | moves, DndAction::Ask), copy);
        assert_eq!(choose_action(moves, copy), moves);
        assert_eq!(choose_action(none, copy), none, "nothing in common");
    }

    #[test]
    fn an_action_preferred_is_one_or_none() {
        assert!(is_one_action(DndAction::empty()));
        assert!(is_one_action(DndAction::Ask));
        assert!(!is_one_action(DndAction::Copy | DndAction::Move));
    }
}
