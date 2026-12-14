//! A seat's two buses ([ADR-0190](../../../../../docs/adr/0190-accessibility-a-session-bus-beside-each-seats-chromium-woken-nothing-awake-at-rest.md)),
//! each a `dbus-daemon` of its own: the accessibility bus, on which Yuna is the AT-SPI registry,
//! and beside it a session bus, given only to the programs started with accessibility, on which
//! Yuna owns `org.a11y.Bus` and says that accessibility is on. Both start with the seat's first
//! program started with accessibility, never before.
//!
//! Each bus's folder is in the programs' folder, `seat-<id>.a11y` and `seat-<id>.session`: its
//! configuration (`bus.conf`), its socket (`bus`) and its log (`bus.log`), where the daemon's
//! output goes, never to Yuna's standard output, through a pipe Yuna reads, bounded as a
//! program's log is and made anew for each daemon. Its configuration ([`configuration`]) is
//! at-spi's own (`bus/accessibility.conf.in` of at-spi2-core 2.62.0), of type `accessibility` or
//! `session`, with its limits lowered, no service folder and no reply timeout: no program is
//! started by a bus, nothing is read again at rest, and no timer runs once every call is
//! answered.
//!
//! **No reply timeout.** dbus-daemon's `reply_timeout` is "never" when the configuration sets
//! none (dbus 1.16.4, `bus/config-parser.c:551`). Set, its timer of the calls waiting for a reply
//! stays armed once they are answered and fires once more, a wake after every walk
//! (`bus/expirelist.c`). Without it, a call to a program that never answers waits as long as the
//! program lives; one that leaves has its calls answered by the daemon at once
//! (`bus/connection.c:1895-1910`). Yuna bounds what such a program costs itself (`flights.rs`),
//! and [`MAX_REPLIES`] covers every call it can have waiting.
//!
//! A bus's stages, all on Yuna's loop, none waiting:
//!
//! 1. **Starting**: `dbus-daemon --nofork --config-file=bus.conf --print-address=<fd>`, the one
//!    `crate::dbus::find_daemon` finds, with the programs' environment of Yuna's variables (never
//!    Yuna's own whole, never the user's session bus). It starts as everything Yuna starts does
//!    ([`yuna_process::spawn_own_process`]): outside the seat's init, in a session of its own, with
//!    SIGKILL as its parent-death signal, so that it ends with Yuna however Yuna ends, and with
//!    none of Yuna's ambient capabilities. Its address comes on the pipe once it listens.
//! 2. **Connecting**: Yuna connects to the address it printed, authenticates, says `Hello`, and
//!    asks for its name on the bus ([`BusKind::name`]); on the accessibility bus, for the bus's
//!    `NameOwnerChanged` signals too.
//! 3. **Ready** once the name is Yuna's. A program is given the addresses once both of its seat's
//!    buses are ready.
//!
//! Each bus's start has [`START_LIMIT`]; past it, or when a stage fails, its daemon is killed.
//! Each bus's exit is watched through its own pidfd, whatever the stage, and apart from the
//! other's: a bus that ends is forgotten, its socket removed, so that a GTK 4 program, which
//! connects without a time limit, never finds a socket with no daemon behind it; the other bus
//! stays. The session bus is the at-spi launcher's pattern: the accessibility bus can end and
//! start again without ending the programs, which GLib ends with their session bus
//! (`gio/gdbusconnection.c:7983`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::Pid;
use yuna_process::{OwnProcess, spawn_own_process};

use super::flights::MAX_WALK_CALLS;
use super::registry::MAX_APPS;
use crate::dbus::MAX_MESSAGE;

/// The longest a bus may take from its daemon's start to Yuna owning its name there: a daemon on
/// an idle machine takes a few milliseconds.
pub(crate) const START_LIMIT: Duration = Duration::from_secs(5);

/// The most connections a bus accepts: a Yuna runs 64 programs at most, Yuna's own beside.
pub(crate) const MAX_CONNECTIONS: usize = 256;

/// The most bytes a bus queues to or from one connection: twice its largest message, what
/// Yuna itself lets wait to be written (`crate::dbus::MAX_UNSENT`, 8 MiB). A sender past it is
/// refused, its call failed, rather than the daemon growing.
pub(crate) const MAX_QUEUED_BYTES: usize = 2 * MAX_MESSAGE;

/// The calls Yuna makes of each bus for itself: its name (`RequestName`) and, on the
/// accessibility bus, its match rule (`AddMatch`).
const OWN_CALLS: usize = 2;

/// The most calls one connection may wait on, past which the bus refuses its next call with an
/// error (`bus/connection.c:2003-2014`): every call Yuna can have waiting on the accessibility
/// bus. That is its walks' calls ([`MAX_WALK_CALLS`]: those in flight, [`super::MAX_IN_FLIGHT`],
/// and the stuck calls of every application, [`MAX_APPS`] times
/// [`super::reader::IN_FLIGHT_PER_APP`]), the process asked of each application embedded
/// ([`MAX_APPS`]), a wake of each connection's root, never two at once on one connection, which
/// may outlive its application's embedding ([`MAX_CONNECTIONS`]), and its own calls
/// ([`OWN_CALLS`]). With no reply timeout, a call to a frozen
/// program waits as long as the program lives: this bound, not a timer, is what holds.
pub(crate) const MAX_REPLIES: usize = MAX_WALK_CALLS + MAX_APPS + MAX_CONNECTIONS + OWN_CALLS;

/// The program each bus runs.
pub(crate) const DAEMON: &str = "dbus-daemon";

/// One of a seat's two buses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BusKind {
    /// The accessibility bus: Yuna is its AT-SPI registry.
    Accessibility,
    /// The session bus of the programs started with accessibility: Yuna owns `org.a11y.Bus`.
    Session,
}

impl BusKind {
    /// The bus as a message names it.
    pub(crate) fn words(self) -> &'static str {
        match self {
            BusKind::Accessibility => "accessibility bus",
            BusKind::Session => "session bus",
        }
    }

    /// The name Yuna owns on it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            BusKind::Accessibility => super::registry::REGISTRY_NAME,
            BusKind::Session => super::session::STATUS_NAME,
        }
    }

    /// Its configuration's `<type>`.
    fn bus_type(self) -> &'static str {
        match self {
            BusKind::Accessibility => "accessibility",
            BusKind::Session => "session",
        }
    }
}

/// The files of a seat's bus, in its folder.
#[derive(Debug, Clone)]
pub(crate) struct BusFiles {
    pub folder: PathBuf,
    pub configuration: PathBuf,
    pub socket: PathBuf,
    pub log: PathBuf,
}

impl BusFiles {
    /// The files of the bus whose folder is `folder`.
    pub(crate) fn in_folder(folder: PathBuf) -> BusFiles {
        BusFiles {
            configuration: folder.join("bus.conf"),
            socket: folder.join("bus"),
            log: folder.join("bus.log"),
            folder,
        }
    }
}

/// The longest path a Unix socket's address holds: `sun_path`'s 108 bytes, its last a NUL.
pub(crate) const MAX_SOCKET_PATH: usize = 107;

/// Refuses a socket path a Unix socket cannot hold, before a daemon is started that could not
/// listen on it and would exit at once, and that no program could reach either.
pub(crate) fn check_socket_path(kind: BusKind, socket: &Path) -> Result<(), String> {
    let length = socket.as_os_str().len();
    if length > MAX_SOCKET_PATH {
        return Err(format!(
            "the {}'s socket, {}, is {length} bytes long, past the {MAX_SOCKET_PATH} a Unix \
             socket's address holds: give Yuna a shorter XDG_RUNTIME_DIR",
            kind.words(),
            socket.display()
        ));
    }
    Ok(())
}

/// The configuration of a bus of `kind`, listening at `address`, which
/// [`crate::dbus::unix_address`] wrote and which needs no escaping in XML: its bytes are letters,
/// digits, `-_/.\*` and `%`. Both buses have the same limits, and neither a reply timeout nor a
/// service folder.
pub(crate) fn configuration(kind: BusKind, address: &str) -> String {
    format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>{bus_type}</type>
  <listen>{address}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_type="method_call"/>
    <allow receive_type="method_return"/>
    <allow receive_type="error"/>
    <allow receive_type="signal"/>
    <allow own="*"/>
  </policy>
  <limit name="max_message_size">{MAX_MESSAGE}</limit>
  <limit name="max_incoming_bytes">{MAX_QUEUED_BYTES}</limit>
  <limit name="max_outgoing_bytes">{MAX_QUEUED_BYTES}</limit>
  <limit name="max_completed_connections">{MAX_CONNECTIONS}</limit>
  <limit name="max_incomplete_connections">64</limit>
  <limit name="max_connections_per_user">{MAX_CONNECTIONS}</limit>
  <limit name="auth_timeout">5000</limit>
  <limit name="max_names_per_connection">64</limit>
  <limit name="max_match_rules_per_connection">512</limit>
  <limit name="max_replies_per_connection">{MAX_REPLIES}</limit>
</busconfig>
"#,
        bus_type = kind.bus_type(),
    )
}

/// A daemon started, and the read end of the pipe its address comes on.
#[derive(Debug)]
pub(crate) struct Started {
    pub pid: Pid,
    /// Readable once it has ended; reaps it.
    pub pidfd: OwnedFd,
    /// Non-blocking: the address, then a new line.
    pub address: OwnedFd,
}

/// Starts `program`, dbus-daemon, for the bus of `kind` whose files are `files`, listening at
/// `address`, with `environment` alone: its folder and configuration made, a stale socket
/// removed, its output written to what `log` makes of its log's path, a pipe's write end. Called
/// from the state thread alone, as the seats' inits are started: the daemon's parent-death signal
/// follows the thread that starts it.
pub(crate) fn start(
    program: &Path,
    kind: BusKind,
    files: &BusFiles,
    address: &str,
    environment: BTreeMap<OsString, OsString>,
    log: impl FnOnce(&Path) -> io::Result<OwnedFd>,
) -> io::Result<Started> {
    match fs::DirBuilder::new().mode(0o700).create(&files.folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    fs::write(&files.configuration, configuration(kind, address))?;
    match fs::remove_file(&files.socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let output = log(&files.log)?;
    let errors = output.try_clone()?;
    let (address_read, address_write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
    let mut command = Command::new(program);
    command
        .arg("--nofork")
        .arg(config_argument(&files.configuration))
        .arg(format!("--print-address={}", address_write.as_raw_fd()))
        .env_clear()
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output))
        .stderr(Stdio::from(errors));
    // Reaped through its pidfd, or `yuna mcp`'s reaping of every child, never by its pid alone.
    let OwnProcess { pid, pidfd } = spawn_own_process(command, &[address_write.as_fd()])?;
    // Its end closes here, the log's with the command: the pipes end when the daemon's ends do.
    drop(address_write);
    Ok(Started {
        pid,
        pidfd,
        address: address_read,
    })
}

/// `--config-file=<path>`, the path's bytes whole.
fn config_argument(path: &Path) -> OsString {
    let mut argument = OsString::from("--config-file=");
    argument.push(path.as_os_str());
    argument
}

/// Reads what the daemon printed of its address on `pipe` into `read`: the address once its
/// line is whole; an error once the pipe ended without one, or a line over 4 KiB. The daemon
/// closes the pipe right after the line, so that its end often comes in the same read.
pub(crate) fn read_address(pipe: &OwnedFd, read: &mut Vec<u8>) -> Result<Option<String>, String> {
    let mut chunk = [0_u8; 512];
    loop {
        match rustix::io::read(pipe, &mut chunk) {
            Ok(0) if read.contains(&b'\n') => break,
            Ok(0) => return Err("dbus-daemon ended its address's pipe without one".to_owned()),
            Ok(count) => {
                read.extend_from_slice(&chunk[..count]);
                if read.len() > 4096 {
                    return Err("dbus-daemon printed an address over 4 KiB".to_owned());
                }
            }
            Err(rustix::io::Errno::AGAIN) => break,
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(format!("dbus-daemon's address cannot be read: {error}")),
        }
    }
    let Some(end) = read.iter().position(|&byte| byte == b'\n') else {
        return Ok(None);
    };
    String::from_utf8(read[..end].to_vec())
        .map(Some)
        .map_err(|_| "dbus-daemon printed an address that is not UTF-8".to_owned())
}

/// Whether the address the daemon printed, `printed`, is the one Yuna asked it to listen at:
/// the same transport and path, its `guid` and other keys aside.
pub(crate) fn is_address(printed: &str, asked: &str) -> bool {
    let path = |address: &str| -> Option<String> {
        let keys = address.strip_prefix("unix:")?;
        keys.split(',')
            .find_map(|key| key.strip_prefix("path="))
            .map(str::to_owned)
    };
    path(printed).is_some() && path(printed) == path(asked)
}

/// Removes a bus's socket, which a daemon killed leaves behind; one already gone is no failure.
pub(crate) fn remove_socket(files: &BusFiles) {
    match fs::remove_file(&files.socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, socket = ?files.socket, "a seat's bus's socket is left")
        }
    }
}

/// Removes a bus's folder, its log with it, when its seat closes.
pub(crate) fn remove_folder(files: &BusFiles) {
    match fs::remove_dir_all(&files.folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, folder = ?files.folder, "a seat's bus's folder is left")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_path_past_a_unix_sockets_address_is_refused() {
        let fits = format!("/{}", "a".repeat(MAX_SOCKET_PATH - 1));
        assert!(check_socket_path(BusKind::Accessibility, Path::new(&fits)).is_ok());
        let past = format!("/{}", "a".repeat(MAX_SOCKET_PATH));
        let refused = check_socket_path(BusKind::Session, Path::new(&past)).expect_err("too long");
        assert!(
            refused.contains("108") || refused.contains("107"),
            "{refused}"
        );
        assert!(refused.starts_with("the session bus's socket"), "{refused}");
    }

    #[test]
    fn the_configuration_lowers_at_spis_limits_and_starts_no_service() {
        for (kind, bus_type) in [
            (BusKind::Accessibility, "accessibility"),
            (BusKind::Session, "session"),
        ] {
            let text = configuration(kind, "unix:path=/run/user/1000/yuna-mcp-7/seat-2.a11y/bus");
            assert!(text.contains(&format!("<type>{bus_type}</type>")), "{text}");
            assert!(
                text.contains(
                    "<listen>unix:path=/run/user/1000/yuna-mcp-7/seat-2.a11y/bus</listen>"
                )
            );
            assert!(text.contains("<auth>EXTERNAL</auth>"));
            // 4 MiB, against at-spi's 1,000,000,000 bytes.
            assert!(text.contains(r#"<limit name="max_message_size">4194304</limit>"#));
            // 8 MiB queued to or from a connection, against at-spi's 1,000,000,000 bytes.
            assert!(text.contains(r#"<limit name="max_incoming_bytes">8388608</limit>"#));
            assert!(text.contains(r#"<limit name="max_outgoing_bytes">8388608</limit>"#));
            // 512 in flight, 128 applications' 32 stuck calls, 128 processes asked, 256
            // connections' roots woken, Yuna's 2.
            assert_eq!(MAX_REPLIES, 512 + 128 * 32 + 128 + 256 + 2);
            assert!(text.contains(r#"<limit name="max_replies_per_connection">4994</limit>"#));
            // No reply timeout: dbus-daemon's default is never, and no timer runs once every
            // call is answered.
            assert!(!text.contains("reply_timeout"), "{text}");
            // No program is started by the bus, so no folder of services is read.
            assert!(!text.contains("servicedir"));
        }
    }

    #[test]
    fn the_address_printed_is_the_one_asked() {
        let asked = "unix:path=/run/user/1000/seat-2.a11y/bus";
        assert!(is_address(
            "unix:path=/run/user/1000/seat-2.a11y/bus,guid=0123",
            asked
        ));
        assert!(is_address(
            "unix:guid=0123,path=/run/user/1000/seat-2.a11y/bus",
            asked
        ));
        assert!(!is_address("unix:path=/elsewhere,guid=0123", asked));
        assert!(!is_address(
            "unix:abstract=/run/user/1000/seat-2.a11y/bus",
            asked
        ));
        assert!(!is_address("tcp:host=localhost", asked));
    }

    #[test]
    fn an_address_line_is_read_whole_and_its_end_is_an_error() {
        let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).expect("a pipe");
        let mut buffer = Vec::new();
        assert_eq!(read_address(&read, &mut buffer), Ok(None));
        rustix::io::write(&write, b"unix:path=/a,guid=").expect("a write");
        assert_eq!(read_address(&read, &mut buffer), Ok(None));
        rustix::io::write(&write, b"01\n").expect("a write");
        assert_eq!(
            read_address(&read, &mut buffer),
            Ok(Some("unix:path=/a,guid=01".to_owned()))
        );
        drop(write);
        let mut empty = Vec::new();
        assert!(read_address(&read, &mut empty).is_err());

        // The line and the pipe's end at once, as dbus-daemon writes them.
        let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).expect("a pipe");
        rustix::io::write(&write, b"unix:path=/b,guid=02\n").expect("a write");
        drop(write);
        let mut buffer = Vec::new();
        assert_eq!(
            read_address(&read, &mut buffer),
            Ok(Some("unix:path=/b,guid=02".to_owned()))
        );
    }
}
