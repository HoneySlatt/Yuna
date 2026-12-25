//! `wp-security-context-v1` ([ADR-0220](../../../../docs/adr/0220-sensitive-protocols-hidden-from-sandboxed-programs-data-control-on-every-seat.md)):
//! a sandbox engine gives Yuna a socket for the programs it isolates, which are then served
//! without the sensitive globals.

use std::io::{ErrorKind, pipe};
use std::os::fd::{AsFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use wayland_client::protocol::wl_registry;
use wayland_client::{EventQueue, delegate_noop};
use wayland_protocols::wp::security_context::v1::client::{
    wp_security_context_manager_v1::WpSecurityContextManagerV1,
    wp_security_context_v1::WpSecurityContextV1,
};
use yuna::{Compositor, MAX_SANDBOXES_PER_SEAT, OWNER_SEAT};
use yuna_types::SeatId;

use crate::assert_rests;
use crate::client::{Client, ProtocolError};
use crate::protocols::hidden_from_sandboxes;
use crate::seats::{settle, two_seats};

/// A sandbox engine: a client that makes security contexts, and an event queue for them.
struct Engine {
    client: Client,
    queue: EventQueue<NoEvents>,
    manager: WpSecurityContextManagerV1,
}

/// A security context has no event.
struct NoEvents;

delegate_noop!(NoEvents: ignore wl_registry::WlRegistry);
delegate_noop!(NoEvents: WpSecurityContextManagerV1);
delegate_noop!(NoEvents: WpSecurityContextV1);

/// A listening socket of a sandbox, and the end of a pipe it lives by.
struct SandboxSocket {
    address: SocketAddr,
    listener: UnixListener,
    /// Kept open while the sandbox lives.
    alive: OwnedFd,
    /// Its other end, for Yuna.
    close: OwnedFd,
}

impl SandboxSocket {
    fn new() -> SandboxSocket {
        static SOCKETS: AtomicU32 = AtomicU32::new(0);
        let number = SOCKETS.fetch_add(1, Ordering::Relaxed);
        // Abstract: no file to remove, and no name another test process takes.
        let name = format!("yuna-test-sandbox-{}-{number}", std::process::id());
        let address = SocketAddr::from_abstract_name(name).expect("an address");
        let (close, alive) = pipe().expect("a pipe");
        SandboxSocket {
            listener: UnixListener::bind_addr(&address).expect("a listening socket"),
            address,
            alive: alive.into(),
            close: close.into(),
        }
    }
}

impl Engine {
    fn connect(compositor: &mut Compositor, seat: SeatId) -> Engine {
        let client = Client::connect_to(compositor, seat);
        let queue = client.connection().new_event_queue();
        let qh = queue.handle();
        let (name, _) = client
            .state
            .announced_globals
            .iter()
            .find(|(_, interface)| interface == "wp_security_context_manager_v1")
            .expect("an unsandboxed client sees the manager");
        let registry = client.connection().display().get_registry(&qh, ());
        let manager = registry.bind(*name, 1, &qh, ());
        Engine {
            client,
            queue,
            manager,
        }
    }

    /// Makes a context of `listener` that lives while `close`'s other end does.
    fn context(&self, listener: impl AsFd, close: impl AsFd) -> WpSecurityContextV1 {
        let qh = self.queue.handle();
        self.manager
            .create_listener(listener.as_fd(), close.as_fd(), &qh, ())
    }

    /// Makes and commits a sandbox as Flatpak does: its address, and what keeps it alive.
    fn sandbox(&mut self, compositor: &mut Compositor) -> (SocketAddr, OwnedFd) {
        let socket = SandboxSocket::new();
        let context = self.context(&socket.listener, &socket.close);
        context.set_sandbox_engine("org.flatpak".to_owned());
        context.set_app_id("org.example.App".to_owned());
        context.set_instance_id("1".to_owned());
        context.commit();
        context.destroy();
        self.client.roundtrip(compositor);
        (socket.address, socket.alive)
    }

    fn error(&mut self, compositor: &mut Compositor) -> (String, u32) {
        let ProtocolError { interface, code } = self.client.protocol_error(compositor);
        (interface, code)
    }
}

/// Connects a program to the sandbox at `address`.
fn connect(compositor: &mut Compositor, address: &SocketAddr) -> Client {
    let stream = UnixStream::connect_addr(address).expect("the sandbox accepts");
    Client::connect_through(compositor, stream)
}

fn is_refused(address: &SocketAddr) -> bool {
    match UnixStream::connect_addr(address) {
        Ok(_) => false,
        Err(error) => {
            assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
            true
        }
    }
}

fn globals(client: &Client) -> Vec<String> {
    let mut names: Vec<String> = client
        .state
        .announced_globals
        .iter()
        .map(|(_, interface)| interface.clone())
        .collect();
    names.sort();
    names
}

/// On the owner's seat and on an agent's, a sandboxed program sees what any client of the seat
/// sees, but the globals `docs/protocols.md` says are hidden from it. Its sandbox outlives the client that made it, and stops with
/// the pipe it lives by: no program connects any more, and the one connected stays.
#[test]
fn a_sandboxed_program_never_sees_the_sensitive_globals() {
    let hidden = hidden_from_sandboxes();
    assert!(!hidden.is_empty());
    for agent in [false, true] {
        let (mut compositor, agent_seat, _) = two_seats();
        let seat = if agent { agent_seat } else { OWNER_SEAT };
        let mut engine = Engine::connect(&mut compositor, seat);
        let seen_outside = globals(&engine.client);
        let (address, alive) = engine.sandbox(&mut compositor);
        drop(engine);
        settle(&mut compositor);

        let mut first = connect(&mut compositor, &address);
        let expected: Vec<String> = seen_outside
            .iter()
            .filter(|name| !hidden.contains(name))
            .cloned()
            .collect();
        assert!(expected.len() < seen_outside.len());
        assert_eq!(globals(&first), expected);
        assert_eq!(globals(&connect(&mut compositor, &address)), expected);
        settle(&mut compositor);
        assert_rests(&mut compositor);

        drop(alive);
        first.roundtrip(&mut compositor);
        assert!(is_refused(&address));
        first.roundtrip(&mut compositor);
        settle(&mut compositor);
        assert_rests(&mut compositor);
    }
}

/// A socket that does not listen, a name given twice and a request after `commit` are the
/// protocol's errors: each ends its engine alone.
#[test]
fn an_engine_that_breaks_the_protocol_leaves_alone() {
    let (mut compositor, seat, _) = two_seats();
    let mut other = Client::connect_to(&mut compositor, seat);
    let manager = "wp_security_context_manager_v1".to_owned();
    let context_name = "wp_security_context_v1".to_owned();

    let mut engine = Engine::connect(&mut compositor, seat);
    let (not_a_socket, _writer) = pipe().expect("a pipe");
    engine.context(&not_a_socket, &not_a_socket);
    assert_eq!(engine.error(&mut compositor), (manager.clone(), 1));

    let mut engine = Engine::connect(&mut compositor, seat);
    let (not_listening, _peer) = UnixStream::pair().expect("a pair");
    engine.context(&not_listening, &not_a_socket);
    assert_eq!(engine.error(&mut compositor), (manager, 1));

    let mut engine = Engine::connect(&mut compositor, seat);
    let socket = SandboxSocket::new();
    let context = engine.context(&socket.listener, &socket.close);
    context.set_app_id("a".to_owned());
    context.set_app_id("a".to_owned());
    assert_eq!(engine.error(&mut compositor), (context_name.clone(), 2));

    let mut engine = Engine::connect(&mut compositor, seat);
    let socket = SandboxSocket::new();
    let context = engine.context(&socket.listener, &socket.close);
    context.commit();
    context.commit();
    assert_eq!(engine.error(&mut compositor), (context_name, 1));

    other.roundtrip(&mut compositor);
    settle(&mut compositor);
}

/// A seat has [`MAX_SANDBOXES_PER_SEAT`] sandboxes, those being made included: one past them has
/// its socket closed, its engine served on; one that ends, or is left unfinished, makes room.
#[test]
fn a_seats_sandboxes_are_bounded() {
    let (mut compositor, seat, _) = two_seats();
    let mut engine = Engine::connect(&mut compositor, seat);
    let unfinished = SandboxSocket::new();
    let unfinished = engine.context(&unfinished.listener, &unfinished.close);
    let mut served: Vec<(SocketAddr, OwnedFd)> = (1..MAX_SANDBOXES_PER_SEAT)
        .map(|_| engine.sandbox(&mut compositor))
        .collect();
    let last = served.last().expect("a sandbox").0.clone();
    connect(&mut compositor, &last);

    let (refused, _alive) = engine.sandbox(&mut compositor);
    assert!(is_refused(&refused));

    unfinished.destroy();
    engine.client.roundtrip(&mut compositor);
    let (taken, _taken_alive) = engine.sandbox(&mut compositor);
    connect(&mut compositor, &taken);

    served.pop();
    engine.client.roundtrip(&mut compositor);
    let (taken, _taken_alive) = engine.sandbox(&mut compositor);
    connect(&mut compositor, &taken);
}

/// A sandbox ends with its seat, and once its engine shut its socket down, which can never accept
/// again: Yuna then rests, rather than try for ever.
#[test]
fn a_sandbox_ends_with_its_seat_or_its_socket() {
    let (mut compositor, seat, other_seat) = two_seats();
    let mut engine = Engine::connect(&mut compositor, seat);
    let (address, _alive) = engine.sandbox(&mut compositor);
    connect(&mut compositor, &address);
    compositor.remove_seat(seat).expect("the seat closes");
    assert!(is_refused(&address));

    let mut engine = Engine::connect(&mut compositor, other_seat);
    let socket = SandboxSocket::new();
    engine.context(&socket.listener, &socket.close).commit();
    engine.client.roundtrip(&mut compositor);
    rustix::net::shutdown(&socket.listener, rustix::net::Shutdown::Both).expect("a shutdown");
    engine.client.roundtrip(&mut compositor);
    engine.client.roundtrip(&mut compositor);
    settle(&mut compositor);
    assert_rests(&mut compositor);
}

/// A sandbox is served from the round that read its `commit` on: at rest no other comes, and its
/// program would wait for ever.
#[test]
fn a_sandbox_is_served_in_the_round_of_its_commit() {
    let (mut compositor, seat, _) = two_seats();
    let mut engine = Engine::connect(&mut compositor, seat);
    settle(&mut compositor);
    let socket = SandboxSocket::new();
    engine.context(&socket.listener, &socket.close).commit();
    engine.client.send();
    let round = Some(Duration::from_secs(5));
    compositor.dispatch(round).expect("the commit's round");

    let clients = compositor.client_pids(seat).len();
    let _program = UnixStream::connect_addr(&socket.address).expect("the sandbox accepts");
    compositor.dispatch(round).expect("the program's round");
    assert_eq!(compositor.client_pids(seat).len(), clients + 1);
}
