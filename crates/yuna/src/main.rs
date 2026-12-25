//! The `yuna` program: reads its command line, and runs the headless compositor until SIGTERM or
//! SIGINT, its IPC socket beside its Wayland socket
//! ([ADR-0184](../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)),
//! or, as `yuna mcp`, the front of an MCP server until its client closes its input, which starts a
//! Yuna for each seat, itself `yuna mcp --seat-server`
//! ([ADR-0222](../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md));
//! or, as `yuna msg`, asks a running Yuna through its IPC socket (`msg.rs`). A panic of the thread
//! that runs either compositor stops it at once (`fatal.rs`). The desktop session does not exist
//! yet (Stage 2); the work in progress is in `docs/PLAN.md`.
//!
//! Every Yuna with a compositor raises its soft limit of open files to the hard one at start
//! ([`yuna_process::raise_open_files_limit`]), since each client may make Yuna hold descriptors; the
//! programs Yuna starts get back the limit it started with.
//!
//! SIGTERM and SIGINT stop either mode cleanly: their handler writes a byte to a pipe whose read
//! end the event loop watches, so that the loop wakes and returns, and the Wayland socket and its
//! lock file are removed. A seat's Yuna also watches SIGCHLD on a pipe of its own, so that the loop
//! reaps the children that ended (`yuna_process::wake_on`); the front watches its Yunas' pidfds.
//!
//! The log goes to standard error, at `YUNA_LOG`'s level. At `debug`, tests and measures read
//! these lines, by their message and their fields:
//!
//! - `window opened` (`shell.rs`), when a window maps;
//! - `frame drawn` (`frames.rs`), for each frame: `took_us`, its drawing's time; `lead_us`, how
//!   long before the boundary it aimed at its refresh was due; `at_once`, whether its output was
//!   idle; `boundary`, the boundary it aimed at; `presented` and `presented_at_us`, the one it
//!   was presented at;
//! - `counters` (`compositor.rs`), after each round that woke: frames drawn, frame callbacks,
//!   configures, commits and wake-ups so far;
//! - `capture copied` (`capture.rs`) and `capture encoded` (`mcp/captures.rs`), each with its
//!   `took_us`.

// The one `thread_local!` ADR-0151 allows, `fatal.rs`'s `STATE_THREAD`: the panic hook runs on
// any thread, given no state, and asks whether it runs on the state thread. Clippy reads its lint's
// level for a macro that makes items at the crate's root alone, so this crate expects it, which
// covers the whole program: a second `thread_local!` here passes clippy, and crates/map.toml,
// which lists each static, makes `scripts/crate-map.py` fail on it.
#![expect(
    clippy::disallowed_macros,
    reason = "fatal.rs's `STATE_THREAD`, the panic hook's mark of the state thread"
)]

mod fatal;
mod msg;

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::ExitCode;

use rustix::process::Signal;
use tracing::Level;
use yuna::ipc;
use yuna::mcp::{Server, Stop};
use yuna::{
    ClockMode, Compositor, Config, Device, Error, OWNER_SEAT, OutputMode, RendererKind,
    XwaylandConfig,
};
use yuna_motion::Settings;
use yuna_process::Interruption;
use yuna_types::SeatId;

// The command line's contract (ADR-0079), held in `tests/contracts/help.txt`. The environment lists
// every variable a user sets that Yuna's own code reads, `TMPDIR` for `yuna mcp`'s agents'
// throwaway homes among them (`mcp/programs/homes.rs`). It leaves out the switches that exist in
// debug builds alone, for the tests of failures: `YUNA_PANIC_ON_TOOL`, `YUNA_PANIC_IN_ENCODERS`,
// `YUNA_SEATS_IN_TREE_MODE` (`mcp/`), `YUNA_IPC_PROTOCOL` (`ipc/server.rs`),
// `YUNA_PANIC_ON_X11_CLOSE` and `YUNA_X11_OWED_BOUND` (`xwayland/manager/`); `YUNA_PARITY_CANARY`,
// read only in a build with the parity script's `parity-canary` feature (`canary.rs`); and the
// variables Yuna's package sets for itself (`flake.nix`): `YUNA_WRAPPED_VARIABLES` and
// `YUNA_CALLER_<name>`, which give mcp's programs the caller's own values back
// (`mcp/programs/environment.rs`). Of the options, it leaves out `--seat-server[=HANDLE]` and
// `--say-why-to=PATH`, which `yuna mcp`'s front starts its seats' Yunas with, and the tests and the
// parity script one server (ADR-0222): no contract, they change as Yuna needs. The libraries read
// their own, xkbcommon's `XKB_*` and Mesa's among them, and mcp's programs are given a few of
// Yuna's (`PROGRAM_VARIABLES` there, beside `yuna-process`'s shared ones).
const HELP: &str = "\
Yuna, a Wayland compositor for Linux.

Usage: yuna --headless [--agent-seat [--floating]] [--gpu[=NODE]] [--renderer=NAME]
                       [--animations | --reduced-motion] [--output MODE]... [--rest-audit]
       yuna mcp [--gpu[=NODE]] [--renderer=NAME] [--animations | --reduced-motion]
                [--output MODE] [--manual-clock] [--rest-audit]
       yuna msg [--json] VERB [ARGUMENTS]
       yuna -h | --help
       yuna -V | --version

Without an argument, Yuna would start the desktop session, which does not exist yet.

Commands:
  mcp                An MCP server on standard input and output, whose tools create seats,
                     start programs on them, list windows, give input, and read the clock.
                     Each seat is a headless Yuna of its own, a process started with it,
                     with its own outputs, Wayland socket, X display, pointer, keyboard and
                     clock; one that ends leaves the others. Logs to standard error; stops
                     when its input closes, or on SIGTERM or SIGINT, and ends its seats and
                     their programs then.
  msg                Ask a running Yuna through its IPC socket, and print its answer: text,
                     a line for each output, workspace, window or message, or with --json the
                     reply's JSON as it came. VERB is one of:
                       version, outputs, workspaces, focused
                       windows [--app-id ID] [--pid PID]
                                    every window, page after page; with --json, one array
                       request JSON one request, sent as written, its reply printed as it came
                       subscribe [KIND]...
                                    the seat's state, its pages of windows, synced, then
                                    each event, of these kinds when given: a line each,
                                    until Yuna stops or the reader leaves
                       wait-window (--app-id ID | --pid PID) [--timeout SECONDS]
                                    the id of a window that has them, there or once it
                                    opens; one or both of --app-id and --pid; with
                                    --json, the window as windows gives it; no timeout
                                    by default
                     The socket is YUNA_SOCKET, else yuna-N in XDG_RUNTIME_DIR beside
                     WAYLAND_DISPLAY's wayland-N; without them, msg asks none. When Yuna
                     does not know a request, msg says whose protocol is the older.

Options:
      --headless     Run without a screen, on virtual outputs drawn offscreen. Prints
                     WAYLAND_DISPLAY=<socket> on standard output, then, when Xwayland is
                     found, DISPLAY=:<number> and XAUTHORITY=<file> for X11 programs, then
                     YUNA_SOCKET=<path>, its IPC socket for yuna msg, yuna-N beside
                     wayland-N, once it listens; logs to standard error, and stops on
                     SIGTERM or SIGINT, its sockets removed.
      --agent-seat   With --headless: serve an agent's seat on the socket rather than the
                     owner's, as an agent's seat of mcp is: a us keyboard, a pointer, Yuna
                     as input method, and the virtual keyboard and pointer for its programs
                     (zwp_virtual_keyboard_v1, zwlr_virtual_pointer_v1), which drive them
                     as in a headless sway.
      --floating     With --headless --agent-seat: open the seat's Wayland (xdg-shell)
                     windows floating, at the size their clients choose and follow, larger
                     than an output if they ask, rather than tiled. X11 windows still tile.
      --gpu[=NODE]   Draw on a GPU's render node rather than on the processor, through
                     Mesa's llvmpipe, or its lavapipe with --renderer=vulkan: NODE's,
                     such as /dev/dri/renderD128 or a link to it in /dev/dri/by-path, or
                     without NODE the primary GPU, the one the firmware showed the boot on,
                     else the first. The log names the node drawn on.
      --renderer=NAME
                     What draws: gles, the default, or vulkan, Yuna's own renderer, which
                     is to replace it.
      --animations   Move windows, the view and workspaces on springs, and fade the special
                     workspace, rather than show each change at once, as without it.
      --reduced-motion
                     Animations under reduced motion: nothing slides, each change shows at
                     once, and the special workspace's fade is kept, shorter.
      --output MODE  Add a virtual output. MODE is WIDTHxHEIGHT@RATE,SCALE[,vrr=MIN][,hdr]:
                     WIDTHxHEIGHT physical pixels, refreshed RATE times a second, at SCALE
                     physical pixels per logical unit; with vrr=MIN, under VRR from MIN to
                     RATE Hz, RATE at least twice MIN; with hdr, announcing the HDR colours
                     of the owner's monitor, a PG32UCDM. Outputs are laid out left to right.
                     Default: one output, 3840x2160@240,1.5. With mcp, given once at most:
                     the mode of each new seat's output.
      --manual-clock With mcp: time moves only when the clock tool advances it, never past
                     real time.
      --rest-audit   Log, for each second in which something woke Yuna, one line at info:
                     what woke it, by source and by client, its process, seat and, with
                     mcp, program, and the frames it drew, by cause. At rest, nothing is
                     logged.
  -h, --help         Print this help
  -V, --version      Print the version

Environment:
  XDG_RUNTIME_DIR    The folder the Wayland and IPC sockets are created in, and with mcp, the
                     folder of its seats' sockets and its programs' logs; required. With
                     msg, where yuna-N is looked for.
  PATH               Where Xwayland is looked for: the first X11 program to connect to a
                     seat's display starts it. Without it, X11 programs get no display. With
                     mcp, where dbus-daemon is looked for too, unless YUNA_DBUS_DAEMON names
                     one.
  YUNA_DBUS_DAEMON   With mcp: the absolute path of the dbus-daemon that runs each seat's
                     accessibility and session buses, rather than the first on PATH.
  YUNA_LOG           What is logged: error, warn, info (the default), debug or trace.
  TMPDIR             With mcp: the folder of its agents' throwaway homes, /tmp if unset.
  YUNA_SOCKET        With msg: the path of the IPC socket to ask, as --headless printed it.
  WAYLAND_DISPLAY    With msg, without YUNA_SOCKET: wayland-N, whose yuna-N is asked.

Exit status:
  0                  Success: the help or the version printed, or a stop asked for: SIGTERM
                     or SIGINT, or, with mcp, its input closed; with msg, Yuna answered,
                     even to a reader that left early, and wait-window found its window.
  1                  A failure: the desktop session, which does not exist yet; a start or a
                     loop that failed; an output that could not be written; with mcp, a
                     client that broke the connection; with msg, a request Yuna refused or
                     could not read, or wait-window's time up with no window found.
  2                  A usage error: an argument, or an output's mode, Yuna does not take;
                     with msg, also no socket to ask, a connection that failed or that Yuna
                     closed before wait-window found its window, or a reply it cannot read.
  101                Yuna's state panicked, a bug: it stopped at once. With mcp, a seat's Yuna
                     that panics ends its programs and itself alone: its calls say why.
";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Request {
    Help,
    Version,
    /// No argument: the desktop session, which does not exist yet.
    Session,
    Headless(Headless),
    /// `yuna mcp`: the front, its options checked, which each seat's Yuna reads again.
    Mcp(Headless),
    /// `yuna mcp --seat-server`: an MCP server with its compositor.
    SeatServer(Headless, SeatServer),
    /// `yuna msg`.
    Msg(msg::Ask),
    /// Arguments Yuna does not take; the reason says why.
    Invalid(String),
}

/// What `--headless` and `mcp` run.
#[derive(Debug, PartialEq)]
struct Headless {
    /// `--renderer`: GLES without it (ADR-0208).
    renderer: RendererKind,
    /// The processor, or a GPU with `--gpu` (ADR-0201).
    device: Device,
    outputs: Vec<OutputMode>,
    /// The manual clock, which `mcp` alone takes.
    manual_clock: bool,
    /// Animations on; off without `--animations` (ADR-0055).
    animations: bool,
    /// Animations on under reduced motion (ADR-0059): `--reduced-motion`.
    reduced_motion: bool,
    /// `--headless`'s socket serves an agent's seat rather than the owner's (ADR-0089).
    agent_seat: bool,
    /// `--floating`: the agent's seat opens its xdg-shell windows floating, at their clients'
    /// sizes (ADR-0169).
    floating: bool,
}

/// How `yuna mcp --seat-server` serves: alone, as the tests of one server and the parity script
/// run it, or for the front that started it (ADR-0222).
#[derive(Debug, Default, PartialEq)]
struct SeatServer {
    /// `--seat-server=HANDLE`: the one seat it serves, behind the front.
    seat: Option<SeatId>,
    /// `--say-why-to=PATH`: the front's pipe, where it writes why it could not start, or its
    /// state's panic.
    say_why_to: Option<PathBuf>,
}

/// What the program logs beside what `YUNA_LOG`'s level shows.
#[derive(Debug, Default, PartialEq)]
struct Logging {
    /// `--rest-audit`: for each second in which something woke Yuna, what woke it and what it
    /// drew (ADR-0062).
    rest_audit: bool,
}

/// Reads the arguments that follow the program's name: what to run, and what to log beside.
/// They are `OsString`s, so that an argument that is not UTF-8 is refused like any other unknown
/// one, never a panic.
fn read_command_line(arguments: impl IntoIterator<Item = OsString>) -> (Request, Logging) {
    let arguments: Vec<OsString> = arguments.into_iter().collect();
    let alone = |request| (request, Logging::default());
    match arguments.as_slice() {
        [] => alone(Request::Session),
        [one] if one == "-h" || one == "--help" => alone(Request::Help),
        [one] if one == "-V" || one == "--version" => alone(Request::Version),
        [first, rest @ ..] if first == "mcp" => read_headless(rest, true),
        [first, rest @ ..] if first == "msg" => alone(match msg::read_arguments(rest) {
            Ok(ask) => Request::Msg(ask),
            Err(reason) => Request::Invalid(reason),
        }),
        _ => read_headless(&arguments, false),
    }
}

/// What the command line asks to run, what it logs left aside.
#[cfg(test)]
fn read_request(arguments: impl IntoIterator<Item = OsString>) -> Request {
    read_command_line(arguments).0
}

/// Reads `--headless`'s options, or, for `mcp`, its own: no `--headless`, which it is already,
/// and `--manual-clock`.
fn read_headless(arguments: &[OsString], mcp: bool) -> (Request, Logging) {
    let invalid = |reason: String| (Request::Invalid(reason), Logging::default());
    let mut headless = mcp;
    let mut renderer = None;
    let mut device = Device::Software;
    let mut manual_clock = false;
    let mut animations = false;
    let mut reduced_motion = false;
    let mut agent_seat = false;
    let mut floating = false;
    let mut rest_audit = false;
    let mut seat_server: Option<SeatServer> = None;
    let mut say_why_to = None;
    let mut outputs = Vec::new();
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--headless") if !headless => headless = true,
            Some(flag)
                if mcp && (flag == "--seat-server" || flag.starts_with("--seat-server=")) =>
            {
                let seat = match flag.strip_prefix("--seat-server=").map(str::parse) {
                    None => None,
                    Some(Ok(handle)) if handle > OWNER_SEAT.0 => Some(SeatId(handle)),
                    Some(_) => return invalid(format!("{flag}: expected a seat's handle")),
                };
                seat_server = Some(SeatServer {
                    seat,
                    say_why_to: None,
                });
            }
            Some(flag) if mcp && flag.starts_with("--say-why-to=") => {
                say_why_to = flag.strip_prefix("--say-why-to=").map(PathBuf::from);
            }
            Some("--rest-audit") if !rest_audit => rest_audit = true,
            Some(flag) if flag == "--gpu" || flag.starts_with("--gpu=") => {
                if device != Device::Software {
                    return invalid("--gpu is given twice".to_owned());
                }
                device = match flag.strip_prefix("--gpu=") {
                    None => Device::Gpu(None),
                    Some("") => {
                        return invalid(
                            "--gpu= needs a render node, such as /dev/dri/renderD128".to_owned(),
                        );
                    }
                    Some(node) => Device::Gpu(Some(PathBuf::from(node))),
                };
            }
            Some(flag) if flag.starts_with("--renderer=") => {
                if renderer.is_some() {
                    return invalid("--renderer is given twice".to_owned());
                }
                renderer = match flag.strip_prefix("--renderer=") {
                    Some("gles") => Some(RendererKind::Gles),
                    Some("vulkan") => Some(RendererKind::Vulkan),
                    _ => return invalid(format!("{flag}: expected gles or vulkan")),
                };
            }
            Some("--renderer") => {
                return invalid("--renderer needs a name: --renderer=vulkan".to_owned());
            }
            Some("--animations") if !animations && !reduced_motion => animations = true,
            Some("--reduced-motion") if !animations && !reduced_motion => reduced_motion = true,
            Some(flag @ "--animations") if animations => {
                return invalid(format!("{flag} is given twice"));
            }
            Some(flag @ "--reduced-motion") if reduced_motion => {
                return invalid(format!("{flag} is given twice"));
            }
            Some("--animations" | "--reduced-motion") => {
                return invalid(
                    "--animations and --reduced-motion are one choice: give one".to_owned(),
                );
            }
            Some("--manual-clock") if mcp && !manual_clock => manual_clock = true,
            Some("--agent-seat") if mcp => {
                return invalid("mcp's seats are agents' already: drop --agent-seat".to_owned());
            }
            Some("--agent-seat") if !agent_seat => agent_seat = true,
            Some("--floating") if mcp => {
                return invalid("mcp's seats open tiled: drop --floating".to_owned());
            }
            Some("--floating") if !floating => floating = true,
            Some("--headless") if mcp => {
                return invalid("mcp is headless already: drop --headless".to_owned());
            }
            Some("--manual-clock") if !mcp => {
                return invalid("--manual-clock is mcp's".to_owned());
            }
            Some(
                flag @ ("--headless" | "--manual-clock" | "--agent-seat" | "--floating"
                | "--rest-audit"),
            ) => {
                return invalid(format!("{flag} is given twice"));
            }
            Some("--output") => match arguments.next().map(|mode| read_output(mode)) {
                Some(Ok(mode)) => outputs.push(mode),
                Some(Err(reason)) => return invalid(reason),
                None => {
                    return invalid("--output needs a mode, such as 1920x1080@60,1".to_owned());
                }
            },
            Some(flag @ ("-h" | "--help" | "-V" | "--version")) => {
                return invalid(format!("{flag} takes no other argument"));
            }
            // Quoted, so that an empty argument shows, and escaped where it is not UTF-8.
            _ => return invalid(format!("unknown argument {argument:?}")),
        }
    }
    if !headless {
        return invalid(
            "--agent-seat, --floating, --gpu, --renderer, --animations, --reduced-motion, \
             --output and --rest-audit need --headless"
                .to_owned(),
        );
    }
    let renderer = renderer.unwrap_or_default();
    if floating && !agent_seat {
        return invalid("--floating needs --headless --agent-seat".to_owned());
    }
    if mcp && outputs.len() > 1 {
        return invalid(
            "mcp takes one --output, each seat's first output; `outputs create` adds more"
                .to_owned(),
        );
    }
    if outputs.is_empty() {
        outputs.push(OutputMode::default());
    }
    let headless = Headless {
        renderer,
        device,
        outputs,
        manual_clock,
        animations,
        reduced_motion,
        agent_seat,
        floating,
    };
    if say_why_to.is_some() && seat_server.is_none() {
        return invalid("--say-why-to= goes with --seat-server".to_owned());
    }
    let request = match seat_server {
        Some(server) => Request::SeatServer(
            headless,
            SeatServer {
                say_why_to,
                ..server
            },
        ),
        None if mcp => Request::Mcp(headless),
        None => Request::Headless(headless),
    };
    (request, Logging { rest_audit })
}

/// Reads an output's mode, `WIDTHxHEIGHT@RATE,SCALE[,vrr=MIN][,hdr]` (ADR-0049), for
/// `--output`.
fn read_output(text: &OsStr) -> Result<OutputMode, String> {
    let text_str = text.to_str().ok_or_else(|| {
        format!(
            "--output {text:?}: expected WIDTHxHEIGHT@RATE,SCALE[,vrr=MIN][,hdr], such as \
             1920x1080@60,1"
        )
    })?;
    text_str
        .parse()
        .map_err(|reason| format!("--output {text_str}: {reason}"))
}

fn main() -> ExitCode {
    let (request, logging) = read_command_line(std::env::args_os().skip(1));
    match request {
        Request::Help => print(HELP),
        Request::Version => print(format!("yuna {}\n", env!("CARGO_PKG_VERSION"))),
        Request::Session => {
            print_error(
                "yuna: the desktop session does not exist yet (Stage 2); run `yuna --headless`\n",
            );
            ExitCode::FAILURE
        }
        Request::Headless(headless) => run_headless(headless, &logging),
        // After `mcp`: what each seat's Yuna is started with.
        Request::Mcp(_) => run_mcp(std::env::args_os().skip(2).collect()),
        Request::SeatServer(headless, server) => run_seat_server(headless, &server, &logging),
        Request::Msg(ask) => msg::run(&ask),
        Request::Invalid(reason) => usage_error(&reason),
    }
}

/// 2, as most command-line programs, for a usage error.
fn usage_error(reason: &str) -> ExitCode {
    print_error(&format!("yuna: {reason}\n\n{HELP}"));
    ExitCode::from(2)
}

fn run_headless(headless: Headless, logging: &Logging) -> ExitCode {
    // Nothing of its own to end: a panic of this thread, which runs the compositor, stops it.
    fatal::install();
    yuna::start_logging(Level::INFO);
    raise_open_files_limit();
    // Before the compositor starts, so that a SIGTERM during its start-up is kept in the pipe and
    // stops it as soon as its loop runs, rather than killing it half started.
    let stop = match wake_on_stop_signals() {
        Ok(stop) => stop,
        Err(error) => {
            print_error(&format!("yuna: cannot handle SIGTERM: {error}\n"));
            return ExitCode::FAILURE;
        }
    };
    let (mut compositor, seat, socket) = match start_compositor(headless) {
        Ok(started) => started,
        Err(exit) => return exit,
    };
    if logging.rest_audit {
        compositor.log_rest_each_second();
    }
    // Once the Wayland socket is bound: this Yuna holds its lock, and so may remove what a killed
    // Yuna left at its yuna-N.
    // Where the Wayland socket was bound: XDG_RUNTIME_DIR, which its binding checked.
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    let mut ipc_socket = match ipc::Server::listen(&compositor, seat, runtime_dir.as_ref(), &socket)
    {
        Ok(server) => server,
        Err(error) => {
            print_error(&format!("yuna: {error}\n"));
            return ExitCode::FAILURE;
        }
    };
    {
        let mut lines = format!("WAYLAND_DISPLAY={}\n", socket.to_string_lossy()).into_bytes();
        if let Some(x11) = compositor.x11_display(seat) {
            lines.extend_from_slice(format!("DISPLAY={}\nXAUTHORITY=", x11.name()).as_bytes());
            // The path as it is, which may not be UTF-8.
            lines.extend_from_slice(x11.xauthority.as_os_str().as_bytes());
            lines.push(b'\n');
        }
        lines.extend_from_slice(b"YUNA_SOCKET=");
        lines.extend_from_slice(ipc_socket.path().as_os_str().as_bytes());
        lines.push(b'\n');
        // A reader that left does not stop the compositor: its clients may know the socket.
        let _ = print(lines);
    }
    match compositor.run_until(stop, |compositor| ipc_socket.serve(compositor)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "the compositor stopped");
            ExitCode::FAILURE
        }
    }
}

/// Starts the compositor `yuna --headless` asks for, listening on a socket in `XDG_RUNTIME_DIR`
/// for the owner's seat, its outputs on it, or with `--agent-seat` for an agent's seat, its
/// outputs on that seat and the owner's seat without output, socket or `wl_seat`, as in `yuna
/// mcp`. Returns it with the seat it serves and the socket's name; reports why it cannot.
fn start_compositor(headless: Headless) -> Result<(Compositor, SeatId, OsString), ExitCode> {
    let config = Config {
        renderer: headless.renderer,
        device: headless.device.clone(),
        animations: animations_of(&headless),
        outputs: if headless.agent_seat {
            Vec::new()
        } else {
            headless.outputs.clone()
        },
        clock: ClockMode::Real,
        listen: !headless.agent_seat,
        announce_owner_seat: !headless.agent_seat,
        xwayland: Some(XwaylandConfig::default()),
        check_scene: false,
    };
    let mut compositor = start(config)?;
    if !headless.agent_seat {
        let socket = compositor.socket_name().map(OsStr::to_os_string);
        return match socket {
            Some(socket) => Ok((compositor, OWNER_SEAT, socket)),
            None => {
                print_error("yuna: the compositor has no socket\n");
                Err(ExitCode::FAILURE)
            }
        };
    }
    let serve = |compositor: &mut Compositor| -> Result<(SeatId, OsString), Error> {
        let seat = compositor.add_seat()?;
        // Before the socket listens, so that no window opens before the seat floats them.
        if headless.floating {
            compositor
                .set_seat_opens_floating(seat, true)
                .map_err(|refusal| Error::Refused(refusal.to_string()))?;
        }
        for mode in &headless.outputs {
            compositor.add_output(seat, *mode)?;
        }
        let socket = compositor.listen_for_seat_in_runtime_dir(seat)?;
        Ok((seat, socket))
    };
    match serve(&mut compositor) {
        Ok((seat, socket)) => Ok((compositor, seat, socket)),
        Err(Error::InvalidOutput(reason)) => Err(usage_error(&reason.to_string())),
        Err(error) => {
            print_error(&format!("yuna: {error}\n"));
            Err(ExitCode::FAILURE)
        }
    }
}

/// The default animations, off unless `--animations` or `--reduced-motion` turned them on.
fn animations_of(headless: &Headless) -> Settings {
    Settings {
        off: !headless.animations && !headless.reduced_motion,
        reduced_motion: headless.reduced_motion,
        ..Settings::default()
    }
}

/// Starts a compositor; reports why it cannot.
fn start(config: Config) -> Result<Compositor, ExitCode> {
    match Compositor::new(config) {
        Ok(compositor) => Ok(compositor),
        Err(Error::InvalidOutput(reason)) => Err(usage_error(&reason.to_string())),
        Err(error) => {
            print_error(&format!("yuna: {error}\n"));
            Err(ExitCode::FAILURE)
        }
    }
}

/// Standard input and output, as the MCP server and its front take them.
fn standard_streams() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok((
        io::stdin().as_fd().try_clone_to_owned()?,
        io::stdout().as_fd().try_clone_to_owned()?,
    ))
}

/// `yuna mcp`: the front, which speaks MCP on standard input and output, until its input closes
/// or a signal stops it, and starts a Yuna for each seat, with `arguments`, its own
/// ([ADR-0222](../../../docs/adr/0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md)).
/// It runs on this thread, the process's first: its seats' Yunas die with the thread that
/// started them.
fn run_mcp(arguments: Vec<OsString>) -> ExitCode {
    yuna::start_logging(Level::INFO);
    let ends = wake_on_stop_signals().and_then(|stop| Ok((stop, standard_streams()?)));
    let run = match ends {
        Ok((stop, (input, output))) => {
            yuna::mcp::run_front(arguments, input, output, stop).map_err(|e| e.to_string())
        }
        Err(error) => Err(format!("cannot use its signals and streams: {error}")),
    };
    match run {
        Ok(stop) => exit_code_of(&stop),
        Err(error) => {
            print_error(&format!("yuna: {error}\n"));
            ExitCode::FAILURE
        }
    }
}

/// How `yuna mcp` exits, by why it stopped.
fn exit_code_of(stop: &Stop) -> ExitCode {
    match stop {
        Stop::InputClosed | Stop::Signal => ExitCode::SUCCESS,
        Stop::Broken(reason) => {
            tracing::error!(%reason, "the client broke the connection");
            ExitCode::FAILURE
        }
    }
}

/// `yuna mcp --seat-server`: an MCP server and its compositor on standard input and output, until
/// its input closes or a signal stops it. Behind the front, it serves one seat, whose handle every
/// line this thread logs carries; alone, it first sweeps the folders that killed servers left, as
/// the front does. A failure to start, or its state's panic, goes to the front's pipe too.
fn run_seat_server(headless: Headless, how: &SeatServer, logging: &Logging) -> ExitCode {
    let on_panic = fatal::install();
    yuna::start_logging(Level::INFO);
    let _logged_with_its_seat = how
        .seat
        .map(|seat| tracing::error_span!("seat", handle = seat.0).entered());
    if let Some(path) = &how.say_why_to {
        // Before anything can fail. Its descriptor is closed in every program Yuna starts.
        match File::options().write(true).open(path) {
            Ok(pipe) => on_panic.say_why_to(pipe),
            Err(error) => tracing::warn!(%error, "the front's pipe cannot be opened"),
        }
    }
    // Executed as `/proc/self/exe`, the process would be named `exe`.
    if how.seat.is_some()
        && let Err(error) = std::fs::write("/proc/self/comm", "yuna")
    {
        tracing::debug!(%error, "the process keeps its name");
    }
    raise_open_files_limit();
    let (server, stop) = match start_seat_server(headless, how, logging) {
        Ok(started) => started,
        Err(error) => {
            on_panic.say_why(&error.to_string());
            print_error(&format!("yuna: {error}\n"));
            return ExitCode::FAILURE;
        }
    };
    // No program can start before the server, so none outlives a panic before this.
    if let Some(folder) = server.programs_folder() {
        on_panic.end_programs_of(folder.to_owned());
    }
    match server.run(stop) {
        Ok(stop) => exit_code_of(&stop),
        Err(error) => {
            tracing::error!(%error, "the compositor stopped");
            ExitCode::FAILURE
        }
    }
}

/// Starts `yuna mcp --seat-server`'s compositor and server; with it, what SIGTERM and SIGINT wake.
/// Its seats' programs run under their seats' inits, which this thread, the one that runs the
/// server, starts, and which end with it however it ends. Yuna becomes its children's subreaper,
/// so that what Xwayland and the buses' daemons start stays under it, to be reaped and ended, on
/// purpose or after a panic of this thread.
fn start_seat_server(
    headless: Headless,
    how: &SeatServer,
    logging: &Logging,
) -> Result<(Server, OwnedFd), Error> {
    let failed = |what: &str, error: io::Error| Error::EventLoop(format!("cannot {what}: {error}"));
    let stop = wake_on_stop_signals().map_err(|e| failed("handle signals", e))?;
    // Only when a child ends, never when one is stopped or continued.
    let children = yuna_process::wake_on(&[Signal::CHILD], Interruption::Restarted)
        .map_err(|e| failed("handle signals", e))?;
    rustix::process::set_child_subreaper(Some(rustix::process::getpid()))
        .map_err(|e| failed("adopt its children's children", e.into()))?;
    let (input, output) =
        standard_streams().map_err(|e| failed("use standard input and output", e))?;
    // No output, no socket and no `wl_seat` for the owner's seat: everything is on the seats
    // agents create (ADR-0078, ADR-0037).
    let seat_output = headless.outputs.first().copied().unwrap_or_default();
    let config = Config {
        outputs: Vec::new(),
        renderer: headless.renderer,
        device: headless.device.clone(),
        clock: if headless.manual_clock {
            ClockMode::Manual
        } else {
            ClockMode::Real
        },
        listen: false,
        announce_owner_seat: false,
        animations: animations_of(&headless),
        // Each seat `seat create` makes gets a display with its socket.
        xwayland: Some(XwaylandConfig::default()),
        check_scene: false,
    };
    let mut compositor = Compositor::new(config)?;
    if logging.rest_audit {
        compositor.log_rest_each_second();
    }
    if how.seat.is_none() {
        yuna::mcp::sweep_folders(&yuna::mcp::runtime_folder()?);
    }
    let mut server = Server::new(compositor, input, output, Some(children))?;
    server.set_seat_output(seat_output);
    if let Some(seat) = how.seat {
        server.serve_front(seat)?;
    }
    Ok((server, stop))
}

/// Installs the handler of SIGTERM and SIGINT, and returns the read end of the pipe it writes to,
/// which becomes readable when either comes.
fn wake_on_stop_signals() -> io::Result<OwnedFd> {
    yuna_process::wake_on(&[Signal::TERM, Signal::INT], Interruption::Restarted)
}

/// Raises the limit of open files before anything starts, so that one client cannot fill Yuna's
/// table at the usual 1,024 ([`yuna_process::raise_open_files_limit`]). A failure leaves the limit as it
/// was, and is logged: it never stops Yuna.
fn raise_open_files_limit() {
    match yuna_process::raise_open_files_limit() {
        Ok(limit) => tracing::debug!(?limit, "the soft limit of open files"),
        Err(error) => tracing::warn!(%error, "the limit of open files could not be raised"),
    }
}

/// Writes to standard output. When the reader has left (`yuna --help | true`), the write fails and
/// the program exits with a failure, without the panic of `print!` and without a message.
fn print(text: impl AsRef<[u8]>) -> ExitCode {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(text.as_ref())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Writes to standard error. If that fails too, nothing is left to report it to: the exit status
/// alone tells.
fn print_error(text: &str) {
    let _ = io::stderr().lock().write_all(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;
    use yuna_colour::description::PG32UCDM;

    fn request(arguments: &[&str]) -> Request {
        read_request(arguments.iter().map(OsString::from))
    }

    fn mode(width: u32, height: u32, rate: f64, scale: f64) -> OutputMode {
        OutputMode::new(width, height, rate, scale).expect("a valid mode")
    }

    #[test]
    fn no_argument_asks_for_a_session() {
        assert_eq!(request(&[]), Request::Session);
    }

    #[test]
    fn help_and_version_have_a_short_and_a_long_form() {
        assert_eq!(request(&["-h"]), Request::Help);
        assert_eq!(request(&["--help"]), Request::Help);
        assert_eq!(request(&["-V"]), Request::Version);
        assert_eq!(request(&["--version"]), Request::Version);
    }

    #[test]
    fn unknown_empty_and_extra_arguments_are_refused() {
        assert!(matches!(request(&["--start"]), Request::Invalid(_)));
        assert!(matches!(request(&[""]), Request::Invalid(_)));
        assert!(matches!(
            request(&["--help", "--version"]),
            Request::Invalid(_)
        ));
        assert!(matches!(
            request(&["--headless", "--help"]),
            Request::Invalid(_)
        ));
    }

    #[test]
    fn an_argument_that_is_not_utf8_is_refused_without_a_panic() {
        let not_utf8 = OsString::from_vec(vec![0x66, 0x6f, 0x80]);
        assert!(matches!(read_request([not_utf8]), Request::Invalid(_)));
        let headless = OsString::from("--headless");
        let output = OsString::from("--output");
        let not_utf8 = OsString::from_vec(vec![0x31, 0x80]);
        assert!(matches!(
            read_request([headless, output, not_utf8]),
            Request::Invalid(_)
        ));
    }

    #[test]
    fn headless_alone_has_one_default_output_on_llvmpipe() {
        assert_eq!(
            request(&["--headless"]),
            Request::Headless(Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![mode(3840, 2160, 240.0, 1.5)],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            })
        );
    }

    #[test]
    fn outputs_are_kept_in_order_and_the_gpu_asked() {
        assert_eq!(
            request(&[
                "--output",
                "1920x1080@60,1",
                "--headless",
                "--gpu",
                "--output",
                "2560x1440@144,1.25",
            ]),
            Request::Headless(Headless {
                renderer: RendererKind::Gles,
                device: Device::Gpu(None),
                outputs: vec![mode(1920, 1080, 60.0, 1.0), mode(2560, 1440, 144.0, 1.25)],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            })
        );
    }

    #[test]
    fn the_agent_seat_is_headless_alone() {
        assert_eq!(
            request(&["--headless", "--agent-seat"]),
            Request::Headless(Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![mode(3840, 2160, 240.0, 1.5)],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: true,
                floating: false,
            })
        );
        for bad in [
            &["--agent-seat"][..],
            &["--headless", "--agent-seat", "--agent-seat"],
            &["mcp", "--agent-seat"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    /// `--floating` makes the agent's seat open its windows floating (ADR-0169): refused
    /// without `--agent-seat`, with `mcp`, and given twice.
    #[test]
    fn floating_windows_are_an_agents_seat_s_alone() {
        assert_eq!(
            request(&["--headless", "--agent-seat", "--floating"]),
            Request::Headless(Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![mode(3840, 2160, 240.0, 1.5)],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: true,
                floating: true,
            })
        );
        for bad in [
            &["--headless", "--floating"][..],
            &["--floating"],
            &["--headless", "--agent-seat", "--floating", "--floating"],
            &["mcp", "--floating"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    #[test]
    fn mcp_takes_the_headless_options_and_the_manual_clock() {
        assert_eq!(
            request(&["mcp"]),
            Request::Mcp(Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![mode(3840, 2160, 240.0, 1.5)],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            })
        );
        assert_eq!(
            request(&[
                "mcp",
                "--manual-clock",
                "--output",
                "1920x1080@60,1",
                "--gpu"
            ]),
            Request::Mcp(Headless {
                renderer: RendererKind::Gles,
                device: Device::Gpu(None),
                outputs: vec![mode(1920, 1080, 60.0, 1.0)],
                manual_clock: true,
                animations: false,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            })
        );
        for bad in [
            &["mcp", "--headless"][..],
            &["mcp", "--manual-clock", "--manual-clock"],
            &["--headless", "--manual-clock"],
            &["--headless", "mcp"],
            &["mcp", "--output"],
            &["mcp", "extra"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    #[test]
    fn malformed_and_out_of_range_outputs_are_refused() {
        for bad in [
            "1920x1080",
            "1920x1080@60",
            "1920@60,1",
            "x1080@60,1",
            "-1920x1080@60,1",
            "1920x1080@60,1,2",
            "0x1080@60,1",
            "1920x1080@0,1",
            "1920x1080@1001,1",
            "1920x1080@NaN,1",
            "1920x1080@60,0.1",
            "1920x1080@60,inf",
            "99999999999x1080@60,1",
        ] {
            assert!(
                matches!(
                    request(&["--headless", "--output", bad]),
                    Request::Invalid(_)
                ),
                "{bad} was accepted"
            );
        }
        assert!(matches!(
            request(&["--headless", "--output"]),
            Request::Invalid(_)
        ));
    }

    #[test]
    fn an_output_takes_vrr_and_hdr_in_either_order() {
        let fixed = mode(1920, 1080, 240.0, 1.0);
        let vrr = fixed.with_vrr(48.0).expect("a range twice as wide");
        let vrr_hdr = vrr.with_hdr(PG32UCDM);
        for (text, expected) in [
            ("1920x1080@240,1,vrr=48,hdr", vrr_hdr),
            ("1920x1080@240,1,hdr,vrr=48", vrr_hdr),
            ("1920x1080@240,1,vrr=48", vrr),
            ("1920x1080@240,1,hdr", fixed.with_hdr(PG32UCDM)),
            // Exactly twice: the narrowest range accepted.
            (
                "1920x1080@240,1,vrr=120",
                fixed.with_vrr(120.0).expect("a range twice as wide"),
            ),
        ] {
            assert_eq!(
                request(&["--headless", "--output", text]),
                Request::Headless(Headless {
                    renderer: RendererKind::Gles,
                    device: Device::Software,
                    outputs: vec![expected],
                    manual_clock: false,
                    animations: false,
                    reduced_motion: false,
                    agent_seat: false,
                    floating: false,
                }),
                "{text}"
            );
        }
        assert_eq!(
            request(&["mcp", "--output", "1920x1080@240,1,hdr,vrr=48"]),
            Request::Mcp(Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![vrr_hdr],
                manual_clock: false,
                animations: false,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            })
        );
    }

    #[test]
    fn a_repeated_unknown_or_malformed_item_and_a_narrow_range_are_named() {
        for (bad, named) in [
            ("1920x1080@240,1,hdr,hdr", "hdr is given twice"),
            ("1920x1080@240,1,hdr,vrr=48,hdr", "hdr is given twice"),
            ("1920x1080@240,1,vrr=48,vrr=60", "vrr is given twice"),
            ("1920x1080@240,1,sdr", "unknown item \"sdr\""),
            ("1920x1080@240,1,HDR", "unknown item \"HDR\""),
            ("1920x1080@240,1,hdr=1", "unknown item \"hdr=1\""),
            ("1920x1080@240,1,vrr", "unknown item \"vrr\""),
            ("1920x1080@240,1,", "unknown item \"\""),
            ("1920x1080@240,1,vrr=abc", "vrr=abc is not a rate in Hz"),
            ("1920x1080@240,1,vrr=", "vrr= is not a rate in Hz"),
            ("1920x1080@240,1,vrr=200", "VRR range of 200 to 240 Hz"),
            ("1920x1080@240,1,hdr,vrr=121", "VRR range of 121 to 240 Hz"),
            ("1920x1080@240,1,vrr=0", "VRR range of 0 to 240 Hz"),
            ("1920x1080@240,1,vrr=-48", "VRR range of -48 to 240 Hz"),
            ("1920x1080@240,1,vrr=NaN", "VRR range of NaN to 240 Hz"),
        ] {
            for command in [
                &["--headless", "--output", bad][..],
                &["mcp", "--output", bad],
            ] {
                match request(command) {
                    Request::Invalid(reason) => {
                        assert!(reason.contains(named), "{bad}: {reason}");
                        assert!(reason.starts_with("--output 1920x1080@240,1,"), "{reason}");
                    }
                    other => panic!("{bad} was accepted: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn animations_are_off_unless_asked_in_both_modes() {
        for (command, mcp) in [
            (&["--headless", "--animations"][..], false),
            (&["mcp", "--animations"], true),
        ] {
            let expected = Headless {
                renderer: RendererKind::Gles,
                device: Device::Software,
                outputs: vec![mode(3840, 2160, 240.0, 1.5)],
                manual_clock: false,
                animations: true,
                reduced_motion: false,
                agent_seat: false,
                floating: false,
            };
            let expected = if mcp {
                Request::Mcp(expected)
            } else {
                Request::Headless(expected)
            };
            assert_eq!(request(command), expected, "{command:?}");
        }
        for bad in [
            &["--headless", "--animations", "--animations"][..],
            &["mcp", "--animations", "--animations"],
            &["--animations"],
        ] {
            match request(bad) {
                Request::Invalid(reason) => assert!(reason.contains("--animations"), "{reason}"),
                other => panic!("{bad:?} was accepted: {other:?}"),
            }
        }
    }

    #[test]
    fn reduced_motion_turns_animations_on_reduced_and_excludes_animations() {
        let Request::Headless(headless) = request(&["--headless", "--reduced-motion"]) else {
            panic!("--headless --reduced-motion was refused");
        };
        assert!(headless.reduced_motion && !headless.animations);
        let settings = animations_of(&headless);
        assert!(!settings.off && settings.reduced_motion);
        assert!(matches!(
            request(&["mcp", "--reduced-motion"]),
            Request::Mcp(Headless {
                reduced_motion: true,
                agent_seat: false,
                ..
            })
        ));
        for bad in [
            &["--headless", "--animations", "--reduced-motion"][..],
            &["--headless", "--reduced-motion", "--animations"],
            &["mcp", "--reduced-motion", "--reduced-motion"],
            &["--reduced-motion"],
        ] {
            match request(bad) {
                Request::Invalid(reason) => {
                    assert!(reason.contains("--reduced-motion"), "{reason}")
                }
                other => panic!("{bad:?} was accepted: {other:?}"),
            }
        }
    }

    #[test]
    fn the_rest_audit_is_asked_once_in_either_mode_and_needs_one() {
        let read = |arguments: &[&str]| read_command_line(arguments.iter().map(OsString::from));
        for command in [
            &["--headless", "--rest-audit"][..],
            &["--rest-audit", "--headless", "--agent-seat"],
            &["mcp", "--manual-clock", "--rest-audit"],
        ] {
            let (request, logging) = read(command);
            assert!(
                matches!(request, Request::Headless(_) | Request::Mcp(_)),
                "{command:?}: {request:?}"
            );
            assert_eq!(logging, Logging { rest_audit: true }, "{command:?}");
        }
        assert_eq!(read(&["--headless"]).1, Logging::default());
        assert_eq!(read(&["mcp"]).1, Logging::default());
        for bad in [
            &["--rest-audit"][..],
            &["--headless", "--rest-audit", "--rest-audit"],
            &["mcp", "--rest-audit", "--rest-audit"],
            &["--rest-audit", "mcp"],
            &["--help", "--rest-audit"],
        ] {
            let (request, logging) = read(bad);
            assert!(
                matches!(request, Request::Invalid(_)),
                "{bad:?}: {request:?}"
            );
            assert_eq!(logging, Logging::default(), "{bad:?}");
        }
    }

    /// `msg` takes its own arguments (`msg.rs`), never the compositor's, and its usage errors are
    /// the program's.
    #[test]
    fn msg_reads_its_own_arguments() {
        assert_eq!(
            request(&["msg", "--json", "outputs"]),
            Request::Msg(msg::Ask {
                json: true,
                verb: msg::Verb::Outputs,
            })
        );
        for bad in [
            &["msg"][..],
            &["msg", "--headless"],
            &["msg", "version", "--output", "1920x1080@60,1"],
            &["--headless", "msg", "version"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    #[test]
    fn the_renderer_is_named_once_and_each_takes_a_gpu() {
        for (arguments, expected) in [
            (
                &["--headless", "--renderer=vulkan"][..],
                RendererKind::Vulkan,
            ),
            (
                &["--headless", "--renderer=gles", "--gpu"],
                RendererKind::Gles,
            ),
            (&["mcp", "--renderer=vulkan"], RendererKind::Vulkan),
            (
                &["--headless", "--renderer=vulkan", "--gpu"],
                RendererKind::Vulkan,
            ),
            (
                &["mcp", "--gpu=/dev/dri/renderD128", "--renderer=vulkan"],
                RendererKind::Vulkan,
            ),
        ] {
            let (Request::Headless(headless) | Request::Mcp(headless)) = request(arguments) else {
                panic!("{arguments:?} was refused");
            };
            assert_eq!(headless.renderer, expected, "{arguments:?}");
        }
        for bad in [
            &["--renderer=vulkan"][..],
            &["--headless", "--renderer"],
            &["--headless", "--renderer", "vulkan"],
            &["--headless", "--renderer="],
            &["--headless", "--renderer=opengl"],
            &["--headless", "--renderer=vulkan", "--renderer=vulkan"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    #[test]
    fn gpu_takes_a_render_node_after_an_equals_sign() {
        let node = |path: &str| Device::Gpu(Some(PathBuf::from(path)));
        let Request::Headless(headless) = request(&["--headless", "--gpu=/dev/dri/renderD128"])
        else {
            panic!("--gpu=NODE refused");
        };
        assert_eq!(headless.device, node("/dev/dri/renderD128"));
        let link = "/dev/dri/by-path/pci-0000:03:00.0-render";
        let Request::Mcp(mcp) = request(&["mcp", &format!("--gpu={link}")]) else {
            panic!("mcp's --gpu=NODE refused");
        };
        assert_eq!(mcp.device, node(link));
        // Checked at start, against the nodes EGL lists, not here: Yuna opens no file to parse.
        let Request::Headless(headless) = request(&["--headless", "--gpu=renderD128"]) else {
            panic!("a relative node refused while parsing");
        };
        assert_eq!(headless.device, node("renderD128"));
        for bad in [
            &["--headless", "--gpu="][..],
            &["--headless", "--gpu", "--gpu=/dev/dri/renderD128"],
            &["--headless", "--gpu=/dev/dri/renderD128", "--gpu"],
            &[
                "--headless",
                "--gpu=/dev/dri/renderD128",
                "--gpu=/dev/dri/renderD129",
            ],
            &["--gpu=/dev/dri/renderD128"],
            &["--headless", "--gpu", "/dev/dri/renderD128"],
        ] {
            assert!(matches!(request(bad), Request::Invalid(_)), "{bad:?}");
        }
    }

    #[test]
    fn flags_given_twice_or_without_headless_are_refused() {
        assert!(matches!(
            request(&["--headless", "--headless"]),
            Request::Invalid(_)
        ));
        assert!(matches!(
            request(&["--headless", "--gpu", "--gpu"]),
            Request::Invalid(_)
        ));
        assert!(matches!(request(&["--gpu"]), Request::Invalid(_)));
        assert!(matches!(
            request(&["--output", "1920x1080@60,1"]),
            Request::Invalid(_)
        ));
    }
}
