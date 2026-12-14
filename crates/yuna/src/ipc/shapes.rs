//! The IPC socket's JSON shapes, written once
//! ([ADR-0180](../../../../docs/adr/0180-the-ipcs-wire-json-lines-its-shapes-written-once-in-yuna-shared-with-mcp.md)):
//! the requests a client sends, read into [`Asked`], and the replies Yuna writes. MCP's results
//! give a window, an output and a workspace with the functions here, so that the two say one fact
//! one way; a refusal's `message` is [`Refusal`]'s sentence, the text MCP gives for it.
//!
//! - **A request** is one JSON object with a snake-case `kind` and flat fields. Fields a kind
//!   does not take are refused, as MCP refuses unknown arguments
//!   ([ADR-0079](../../../../docs/adr/0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)).
//!   The reads are `version`, `outputs`, `workspaces`, `windows` and `focused`; `subscribe`
//!   turns the connection into a stream; each command of [`yuna_ipc::Command`] is a kind of its
//!   own, mapped to it by [`asked`], whose match names every kind.
//! - **A reply** is `{"ok": …}`; `{"refused": {"reason": …, …, "message": …}}` for a command
//!   refused or a kind Yuna does not know (`unknown_command`); `{"error": {"reason": …,
//!   "message": …}}` for a request Yuna cannot read ([`Unreadable`]).
//! - **A subscription's messages**, each one object with its snake-case `kind`
//!   ([ADR-0182](../../../../docs/adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)):
//!   `state` ([`state_json`]), further `windows` pages ([`windows_page_json`]), `synced`,
//!   `missed`, and each event as MCP's `events` gives it ([`event_fields`], written once in the
//!   seat's log, `log.rs`).
//! - Readers skip what they do not know: a reply may gain fields. A change of a shape is an edit of
//!   `crates/yuna/tests/contracts/socket.json`, which the contract test checks both ways
//!   ([ADR-0181](../../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
//!
//! What keeps the kinds, the code and the contract file together:
//!
//! - `Command` and `Refusal` are `#[non_exhaustive]`, so a match on them outside `yuna-ipc` needs
//!   a wildcard, which the compiler cannot check. [`command_kind`] and [`refusal_json`] name every
//!   variant beside it, under clippy's `wildcard_enum_match_arm`: a variant added to `yuna-ipc`
//!   fails the lints until it is named there. The lint reaches no further: the variant's kind in
//!   `Request`, in [`KINDS`] and in the contract file is the author's to add.
//! - [`KINDS`] lists every kind; a test here reads each one, never as a kind Yuna does not know.
//!   `tests/contracts.rs` requires the contract file's requests to be those kinds, each once,
//!   each read as its kind, with one example of each kind that has optional fields, read without
//!   them; its refusals to be those its list of refusals gives, and its errors those of
//!   [`ErrorReason::ALL`]; its stream to hold `state`, `windows`, `synced`, `missed` and one
//!   example of each event the socket tells, every `Kind` but MCP's own, each shaped as the log
//!   writes it.
//! - What no check sees: a kind added to `Request` but not to [`KINDS`], a refusal named in
//!   [`refusal_json`] but missing from that test's list, and an event kind of `yuna-ipc` that
//!   [`event_fields`] gives no field. Review sees them.

use serde::Deserialize;
use serde_json::error::Category;
use serde_json::{Map, Value, json};
use yuna_ipc::{Command, OutputSettings, ProtocolError, Refusal};
use yuna_layout::WorkspaceInfo;
use yuna_types::{Direction, OutputId, Rect, Tiling, WindowId};

use super::log::Kind;
use crate::compositor::{OutputDescription, WindowDescription};

/// The socket's protocol revision, which `version` answers and `yuna msg` compares with its own.
/// Raised by one in the same commit as any `changed-` or `removed-` changelog fragment of the
/// socket, never for an `added-` one
/// ([ADR-0181](../../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
pub const PROTOCOL: u32 = 2;

/// How many windows a page of `windows` lists at most, and by default. A window takes about 450
/// bytes of JSON, so that a page is about 460 KB. Its three texts are cut at
/// [`MAX_EVENT_TEXT`](yuna_ipc::MAX_EVENT_TEXT) bytes, each byte six once escaped at the very
/// worst: about 10 KB a window, 10 MB a page.
pub const MAX_WINDOWS_PER_PAGE: usize = 1024;

/// What a request asks, once read.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// A read, answered from the compositor's state.
    Read(Read),
    /// A command, run through `Compositor::command`.
    Command(Command),
    /// The seat's state, then its events, of these kinds when given, never one MCP's own: the
    /// connection becomes a stream (`server.rs`).
    Subscribe(Option<Vec<Kind>>),
    /// A kind Yuna does not know: refused with `unknown_command`.
    Unknown,
}

/// A read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    /// Yuna's version and the protocol revision.
    Version,
    /// The seat's outputs.
    Outputs,
    /// The seat's workspaces, output by output.
    Workspaces,
    /// A page of the seat's windows.
    Windows(WindowsAsk),
    /// The window the seat focuses.
    Focused,
}

impl Read {
    /// Its kind, as a request names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Read::Version => "version",
            Read::Outputs => "outputs",
            Read::Workspaces => "workspaces",
            Read::Windows(_) => "windows",
            Read::Focused => "focused",
        }
    }
}

/// What a page of `windows` asks: the windows whose id is above `after`, in id order, of
/// application id `app_id` and process `pid` when given, `limit` at most, [`MAX_WINDOWS_PER_PAGE`]
/// by default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsAsk {
    /// The cursor: a page starts after this window, the last one's `next`.
    pub after: Option<WindowId>,
    /// How many windows the page lists at most ([`WindowsAsk::page_size`]).
    pub limit: Option<u64>,
    /// Only the windows of this application id.
    pub app_id: Option<String>,
    /// Only the windows of this process.
    pub pid: Option<i32>,
}

impl WindowsAsk {
    /// How many windows the page lists at most; refused, with what to give, outside 1 to
    /// [`MAX_WINDOWS_PER_PAGE`].
    pub fn page_size(&self) -> Result<usize, Unreadable> {
        match self.limit {
            None => Ok(MAX_WINDOWS_PER_PAGE),
            Some(limit) => usize::try_from(limit)
                .ok()
                .filter(|limit| (1..=MAX_WINDOWS_PER_PAGE).contains(limit))
                .ok_or_else(|| Unreadable {
                    reason: ErrorReason::InvalidValue,
                    message: format!("limit is 1 to {MAX_WINDOWS_PER_PAGE}: {limit} was given"),
                }),
        }
    }
}

/// Why a request could not be read, or a connection is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorReason {
    /// Not one JSON object: not JSON, cut, or another value.
    Malformed,
    /// A field its kind does not take.
    UnknownField,
    /// A field its kind needs is missing, `kind` included.
    MissingField,
    /// A field of the wrong type, or out of its range.
    InvalidValue,
    /// A line past [`MAX_LINE`](super::MAX_LINE): the connection is closed after it.
    LineTooLong,
    /// The socket serves [`MAX_CONNECTIONS`](super::MAX_CONNECTIONS) already: the connection is
    /// closed after it.
    TooManyConnections,
}

impl ErrorReason {
    /// Every reason, in the contract file's order.
    pub const ALL: [ErrorReason; 6] = [
        ErrorReason::Malformed,
        ErrorReason::UnknownField,
        ErrorReason::MissingField,
        ErrorReason::InvalidValue,
        ErrorReason::LineTooLong,
        ErrorReason::TooManyConnections,
    ];

    /// The reason an `error` reply names `name`; none for one this revision does not know, a
    /// newer Yuna's.
    pub fn from_name(name: &str) -> Option<ErrorReason> {
        ErrorReason::ALL
            .into_iter()
            .find(|reason| reason.name() == name)
    }

    /// Its name, as an `error` reply's `reason` gives it.
    pub fn name(self) -> &'static str {
        match self {
            ErrorReason::Malformed => "malformed",
            ErrorReason::UnknownField => "unknown_field",
            ErrorReason::MissingField => "missing_field",
            ErrorReason::InvalidValue => "invalid_value",
            ErrorReason::LineTooLong => "line_too_long",
            ErrorReason::TooManyConnections => "too_many_connections",
        }
    }
}

/// A request Yuna could not read, or a connection it does not serve: why, for a program, and a
/// sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable {
    /// Why, for a program.
    pub reason: ErrorReason,
    /// Why, for a person.
    pub message: String,
}

/// Every kind of request this revision reads, the reads first, then `subscribe`, then the
/// commands in [`yuna_ipc::Command`]'s order: a variant of `Request` each, `Unknown` apart. The
/// contract file holds an example of each.
pub const KINDS: [&str; 28] = [
    "version",
    "outputs",
    "workspaces",
    "windows",
    "focused",
    "subscribe",
    "focus_window",
    "focus",
    "focus_output",
    "focus_workspace",
    "focus_workspace_relative",
    "move_focused",
    "add_workspace",
    "remove_workspace",
    "move_window_to_workspace",
    "toggle_special",
    "move_window_to_special",
    "move_window_to_output",
    "set_tiling",
    "set_full_width",
    "set_fullscreen",
    "set_floating",
    "set_floating_size",
    "close_window",
    "minimise",
    "add_output",
    "remove_output",
    "configure_output",
];

/// A request as it comes, one variant per kind, each named in [`KINDS`]. Each has braces, so that
/// `deny_unknown_fields` reaches it: serde ignores the fields of a unit variant. A window or an
/// output is its id; a command's `window` left out is the window the seat focuses.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Version {},
    Outputs {},
    Workspaces {},
    Windows {
        after: Option<u64>,
        limit: Option<u64>,
        app_id: Option<String>,
        pid: Option<i32>,
    },
    Focused {},
    Subscribe {
        kinds: Option<Vec<Kind>>,
    },
    FocusWindow {
        window: u64,
    },
    Focus {
        direction: WireDirection,
    },
    FocusOutput {
        output: u64,
    },
    FocusWorkspace {
        name: String,
    },
    FocusWorkspaceRelative {
        direction: WireDirection,
    },
    MoveFocused {
        direction: WireDirection,
    },
    AddWorkspace {
        name: String,
        output: Option<u64>,
    },
    RemoveWorkspace {
        name: String,
    },
    MoveWindowToWorkspace {
        window: Option<u64>,
        workspace: String,
    },
    ToggleSpecial {
        name: String,
    },
    MoveWindowToSpecial {
        window: Option<u64>,
        special: String,
    },
    MoveWindowToOutput {
        window: Option<u64>,
        output: u64,
    },
    SetTiling {
        tiling: WireTiling,
    },
    SetFullWidth {
        window: Option<u64>,
        on: bool,
    },
    SetFullscreen {
        window: Option<u64>,
        on: bool,
    },
    SetFloating {
        window: Option<u64>,
        on: bool,
    },
    SetFloatingSize {
        window: Option<u64>,
        width: u32,
        height: u32,
    },
    CloseWindow {
        window: Option<u64>,
    },
    Minimise {
        window: Option<u64>,
    },
    AddOutput {
        width: Option<u32>,
        height: Option<u32>,
        rate: Option<f64>,
        scale: Option<f64>,
        vrr_min: Option<f64>,
        hdr: Option<bool>,
    },
    RemoveOutput {
        output: u64,
    },
    ConfigureOutput {
        output: u64,
        width: Option<u32>,
        height: Option<u32>,
        rate: Option<f64>,
        scale: Option<f64>,
        vrr_min: Option<f64>,
        hdr: Option<bool>,
    },
    /// A kind this revision does not know: a newer client's.
    #[serde(other)]
    Unknown,
}

/// A direction, as a lower-case word.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WireDirection {
    Left,
    Right,
    Up,
    Down,
}

impl From<WireDirection> for Direction {
    fn from(direction: WireDirection) -> Direction {
        match direction {
            WireDirection::Left => Direction::Left,
            WireDirection::Right => Direction::Right,
            WireDirection::Up => Direction::Up,
            WireDirection::Down => Direction::Down,
        }
    }
}

/// How a workspace tiles, as a lower-case word.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WireTiling {
    Scrolling,
    Dwindle,
}

impl From<WireTiling> for Tiling {
    fn from(tiling: WireTiling) -> Tiling {
        match tiling {
            WireTiling::Scrolling => Tiling::Scrolling,
            WireTiling::Dwindle => Tiling::Dwindle,
        }
    }
}

/// Reads one request, a line without its newline: what it asks, or why it cannot be read.
///
/// serde reads an internally tagged enum from an array too, its tag first, and takes a number
/// as a tag, the index of a kind: so the line is read as JSON first, and must be an object whose
/// `kind` is a string.
pub fn read_request(line: &[u8]) -> Result<Asked, Unreadable> {
    let value: Value = serde_json::from_slice(line).map_err(unreadable_of)?;
    let Value::Object(fields) = &value else {
        return Err(Unreadable {
            reason: ErrorReason::Malformed,
            message: "a request is one JSON object on one line, such as {\"kind\":\"version\"}"
                .to_owned(),
        });
    };
    match fields.get("kind") {
        Some(Value::String(_)) => {}
        Some(_) => {
            return Err(Unreadable {
                reason: ErrorReason::InvalidValue,
                message: "kind is a string, such as \"version\"".to_owned(),
            });
        }
        None => {
            return Err(Unreadable {
                reason: ErrorReason::MissingField,
                message: "missing field `kind`, such as \"version\"".to_owned(),
            });
        }
    }
    serde_json::from_value(value)
        .map_err(unreadable_of)
        .and_then(asked)
}

/// Why serde could not read a request. serde names an unknown or a missing field in its message
/// alone, always in these words (`serde::de::Error::unknown_field` and `missing_field`).
fn unreadable_of(error: serde_json::Error) -> Unreadable {
    let message = error.to_string();
    let reason = match error.classify() {
        Category::Data if message.starts_with("unknown field") => ErrorReason::UnknownField,
        Category::Data if message.starts_with("missing field") => ErrorReason::MissingField,
        Category::Data => ErrorReason::InvalidValue,
        Category::Syntax | Category::Eof | Category::Io => ErrorReason::Malformed,
    };
    Unreadable { reason, message }
}

/// What `request` asks: the one mapping from the wire's kinds to the reads, the subscription
/// and [`yuna_ipc::Command`], whose match names every kind, so that a kind added cannot compile
/// without what it asks. Refuses a subscription's kinds that name none, or MCP's own.
fn asked(request: Request) -> Result<Asked, Unreadable> {
    let window = |id: Option<u64>| id.map(WindowId);
    let command = match request {
        Request::Version {} => return Ok(Asked::Read(Read::Version)),
        Request::Outputs {} => return Ok(Asked::Read(Read::Outputs)),
        Request::Workspaces {} => return Ok(Asked::Read(Read::Workspaces)),
        Request::Windows {
            after,
            limit,
            app_id,
            pid,
        } => {
            return Ok(Asked::Read(Read::Windows(WindowsAsk {
                after: after.map(WindowId),
                limit,
                app_id,
                pid,
            })));
        }
        Request::Focused {} => return Ok(Asked::Read(Read::Focused)),
        Request::Subscribe { kinds } => return subscription_kinds(kinds).map(Asked::Subscribe),
        Request::Unknown => return Ok(Asked::Unknown),
        Request::FocusWindow { window } => Command::FocusWindow(WindowId(window)),
        Request::Focus { direction } => Command::Focus(direction.into()),
        Request::FocusOutput { output } => Command::FocusOutput(OutputId(output)),
        Request::FocusWorkspace { name } => Command::FocusWorkspace(name),
        Request::FocusWorkspaceRelative { direction } => {
            Command::FocusWorkspaceRelative(direction.into())
        }
        Request::MoveFocused { direction } => Command::MoveFocused(direction.into()),
        Request::AddWorkspace { name, output } => Command::AddWorkspace {
            name,
            output: output.map(OutputId),
        },
        Request::RemoveWorkspace { name } => Command::RemoveWorkspace(name),
        Request::MoveWindowToWorkspace {
            window: id,
            workspace,
        } => Command::MoveWindowToWorkspace {
            window: window(id),
            workspace,
        },
        Request::ToggleSpecial { name } => Command::ToggleSpecial(name),
        Request::MoveWindowToSpecial {
            window: id,
            special,
        } => Command::MoveWindowToSpecial {
            window: window(id),
            special,
        },
        Request::MoveWindowToOutput { window: id, output } => Command::MoveWindowToOutput {
            window: window(id),
            output: OutputId(output),
        },
        Request::SetTiling { tiling } => Command::SetTiling(tiling.into()),
        Request::SetFullWidth { window: id, on } => Command::SetFullWidth {
            window: window(id),
            on,
        },
        Request::SetFullscreen { window: id, on } => Command::SetFullscreen {
            window: window(id),
            on,
        },
        Request::SetFloating { window: id, on } => Command::SetFloating {
            window: window(id),
            on,
        },
        Request::SetFloatingSize {
            window: id,
            width,
            height,
        } => Command::SetFloatingSize {
            window: window(id),
            width,
            height,
        },
        Request::CloseWindow { window: id } => Command::CloseWindow(window(id)),
        Request::Minimise { window: id } => Command::Minimise(window(id)),
        Request::AddOutput {
            width,
            height,
            rate,
            scale,
            vrr_min,
            hdr,
        } => Command::AddOutput(output_settings(width, height, rate, scale, vrr_min, hdr)),
        Request::RemoveOutput { output } => Command::RemoveOutput(OutputId(output)),
        Request::ConfigureOutput {
            output,
            width,
            height,
            rate,
            scale,
            vrr_min,
            hdr,
        } => Command::ConfigureOutput {
            output: OutputId(output),
            settings: output_settings(width, height, rate, scale, vrr_min, hdr),
        },
    };
    Ok(Asked::Command(command))
}

/// The kinds a subscription asks, as given: none for every kind the socket tells. An empty list
/// is refused, as MCP's `events` refuses it, and so is `program_exited`, MCP's own, which the
/// socket never tells.
fn subscription_kinds(kinds: Option<Vec<Kind>>) -> Result<Option<Vec<Kind>>, Unreadable> {
    let invalid = |message: &str| Unreadable {
        reason: ErrorReason::InvalidValue,
        message: message.to_owned(),
    };
    match &kinds {
        Some(kinds) if kinds.is_empty() => Err(invalid(
            "kinds names one kind at least: leave it out for every kind",
        )),
        Some(kinds) if kinds.contains(&Kind::ProgramExited) => Err(invalid(
            "program_exited is yuna mcp's own: the socket tells no program's exit",
        )),
        _ => Ok(kinds),
    }
}

/// The kind of `command` on the wire: the way back of `asked`, for the log and the contract's
/// test. It names every variant: one added to `yuna-ipc` fails clippy's
/// `wildcard_enum_match_arm` here until it is named; its kind in `asked`, in [`KINDS`] and in the
/// contract file are added by hand.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn command_kind(command: &Command) -> &'static str {
    match command {
        Command::FocusWindow(_) => "focus_window",
        Command::Focus(_) => "focus",
        Command::FocusOutput(_) => "focus_output",
        Command::FocusWorkspace(_) => "focus_workspace",
        Command::FocusWorkspaceRelative(_) => "focus_workspace_relative",
        Command::MoveFocused(_) => "move_focused",
        Command::AddWorkspace { .. } => "add_workspace",
        Command::RemoveWorkspace(_) => "remove_workspace",
        Command::MoveWindowToWorkspace { .. } => "move_window_to_workspace",
        Command::ToggleSpecial(_) => "toggle_special",
        Command::MoveWindowToSpecial { .. } => "move_window_to_special",
        Command::MoveWindowToOutput { .. } => "move_window_to_output",
        Command::SetTiling(_) => "set_tiling",
        Command::SetFullWidth { .. } => "set_full_width",
        Command::SetFullscreen { .. } => "set_fullscreen",
        Command::SetFloating { .. } => "set_floating",
        Command::SetFloatingSize { .. } => "set_floating_size",
        Command::CloseWindow(_) => "close_window",
        Command::Minimise(_) => "minimise",
        Command::AddOutput(_) => "add_output",
        Command::RemoveOutput(_) => "remove_output",
        Command::ConfigureOutput { .. } => "configure_output",
        // A command of a newer `yuna-ipc` than this module: the lint above names it.
        _ => "unknown",
    }
}

/// A command's output settings from a request's values: the socket's `add_output` and
/// `configure_output`, and MCP's `outputs`.
pub(crate) fn output_settings(
    width: Option<u32>,
    height: Option<u32>,
    rate: Option<f64>,
    scale: Option<f64>,
    vrr_min: Option<f64>,
    hdr: Option<bool>,
) -> OutputSettings {
    let mut settings = OutputSettings::default();
    settings.width = width;
    settings.height = height;
    settings.rate = rate;
    settings.scale = scale;
    settings.vrr_min = vrr_min;
    settings.hdr = hdr;
    settings
}

/// A reply that answers: `{"ok": value}`.
pub fn ok_reply(value: Value) -> Value {
    json!({ "ok": value })
}

/// A command refused, or a kind Yuna does not know: `{"refused": …}`.
pub fn refused_reply(refusal: &Refusal) -> Value {
    json!({ "refused": refusal_json(refusal) })
}

/// A request Yuna could not read, or a connection it does not serve: `{"error": …}`.
pub fn error_reply(unreadable: &Unreadable) -> Value {
    json!({ "error": { "reason": unreadable.reason.name(), "message": unreadable.message } })
}

/// A refusal: its `reason`, the variant's name in snake case; the variant's data as fields; and
/// its `message`, [`Refusal`]'s sentence, MCP's text for it. It names every variant: one added to
/// `yuna-ipc` fails clippy's `wildcard_enum_match_arm` here until it has its reason; its example
/// in the contract file, and in `tests/contracts.rs`'s list of refusals, are added by hand.
#[deny(clippy::wildcard_enum_match_arm)]
pub fn refusal_json(refusal: &Refusal) -> Value {
    let (reason, fields) = match refusal {
        Refusal::UnknownSeat(seat) => ("unknown_seat", json!({ "seat": seat.0 })),
        Refusal::UnknownOutput(output) => ("unknown_output", json!({ "output": output.0 })),
        Refusal::UnknownWindow(window) => ("unknown_window", json!({ "window": window.0 })),
        Refusal::UnknownWorkspace(name) => ("unknown_workspace", json!({ "workspace": name })),
        Refusal::WindowNotOnSeat(window, seat) => (
            "window_not_on_seat",
            json!({ "window": window.0, "seat": seat.0 }),
        ),
        Refusal::OutputNotOnSeat(output, seat) => (
            "output_not_on_seat",
            json!({ "output": output.0, "seat": seat.0 }),
        ),
        Refusal::NoFocusedWindow => ("no_focused_window", json!({})),
        Refusal::AlreadyExists => ("already_exists", json!({})),
        Refusal::InvalidValue => ("invalid_value", json!({})),
        Refusal::NotEmpty => ("not_empty", json!({})),
        Refusal::OutputOfAnotherSeat => ("output_of_another_seat", json!({})),
        Refusal::SeatWithoutOutput => ("seat_without_output", json!({})),
        Refusal::WorkspaceWithoutOutput => ("workspace_without_output", json!({})),
        Refusal::WindowTiled => ("window_tiled", json!({})),
        Refusal::PinnedNotFullscreen => ("pinned_not_fullscreen", json!({})),
        Refusal::ScreenHeld => ("screen_held", json!({})),
        Refusal::PinnedOutsideShownWorkspace => ("pinned_outside_shown_workspace", json!({})),
        Refusal::PinnedNotFloating => ("pinned_not_floating", json!({})),
        Refusal::WindowMinimised => ("window_minimised", json!({})),
        Refusal::WindowWithoutOutput => ("window_without_output", json!({})),
        Refusal::WindowNotShown => ("window_not_shown", json!({})),
        // The value and its range are in the sentence, the command line's own words.
        Refusal::InvalidOutputValue(_) => ("invalid_output_value", json!({})),
        Refusal::OutputPastRendererLimit {
            width,
            height,
            limit,
        } => (
            "output_past_renderer_limit",
            json!({ "width": width, "height": height, "limit": limit }),
        ),
        Refusal::OutputSidePastBound {
            width,
            height,
            most,
        } => (
            "output_side_past_bound",
            json!({ "width": width, "height": height, "most": most }),
        ),
        Refusal::OutputPixelsPastBound {
            width,
            height,
            total,
            most,
            outputs,
        } => (
            "output_pixels_past_bound",
            json!({
                "width": width, "height": height, "total": total, "most": most,
                "outputs": outputs,
            }),
        ),
        Refusal::TooManyOutputs(most) => ("too_many_outputs", json!({ "most": most })),
        Refusal::LastOutputOfSeat(output) => ("last_output_of_seat", json!({ "output": output.0 })),
        Refusal::OutputRefusedByLayout(why) => (
            "output_refused_by_layout",
            json!({ "layout": refusal_json(why) }),
        ),
        // The renderer's reason is in the sentence.
        Refusal::RendererFailed(_) => ("renderer_failed", json!({})),
        Refusal::WorkspaceNamePastBound { bytes, most } => (
            "workspace_name_past_bound",
            json!({ "bytes": bytes, "most": most }),
        ),
        Refusal::UnknownCommand => ("unknown_command", json!({})),
        // A reason of a newer `yuna-ipc` than this module: the lint above names it.
        _ => ("other", json!({})),
    };
    // Each arm above gives an object.
    let mut object = if let Value::Object(fields) = fields {
        fields
    } else {
        Map::new()
    };
    object.insert("reason".to_owned(), json!(reason));
    object.insert("message".to_owned(), json!(refusal.to_string()));
    Value::Object(object)
}

/// `version`'s answer: Yuna's version, the workspace's, and the protocol revision it speaks.
pub(crate) fn version_json(protocol: u32) -> Value {
    json!({ "version": env!("CARGO_PKG_VERSION"), "protocol": protocol })
}

/// `outputs`' answer, MCP's `outputs list`'s too: each output described.
pub(crate) fn outputs_json<'a>(outputs: impl Iterator<Item = &'a OutputDescription>) -> Value {
    json!({ "outputs": outputs.map(output_json).collect::<Vec<Value>>() })
}

/// `workspaces`' answer, MCP's `workspaces`' too: each output, with its workspaces.
pub(crate) fn workspaces_json(outputs: &[(OutputId, Vec<WorkspaceInfo>)]) -> Value {
    json!({ "outputs": workspaces_of_outputs(outputs) })
}

/// Each output, with its workspaces: what `workspaces` and a subscription's `state` list.
fn workspaces_of_outputs(outputs: &[(OutputId, Vec<WorkspaceInfo>)]) -> Vec<Value> {
    outputs
        .iter()
        .map(|(output, workspaces)| {
            json!({
                "output": output.0,
                "workspaces": workspaces.iter().map(workspace_json).collect::<Vec<Value>>(),
            })
        })
        .collect()
}

/// A page of `windows`: its windows, and `next`, the cursor of the next page, null when no more
/// window matches.
pub(crate) fn windows_json(windows: &[WindowDescription], next: Option<WindowId>) -> Value {
    json!({
        "windows": windows.iter().map(window_json).collect::<Vec<Value>>(),
        "next": next.map(|window| window.0),
    })
}

/// A command's answer when it made nothing to tell: `{}`.
pub(crate) fn applied_json() -> Value {
    json!({})
}

/// A subscription's `state`, its first message and the first after `missed`: `seq`, the log's
/// position, after which its events follow; the seat's `outputs`, as `outputs` gives them, and
/// their `workspaces`, as `workspaces` gives them; the window it `focused`, null for none; and the
/// first page of its `windows`, with `next`, the cursor of the next page, null when it holds
/// every window.
pub(crate) fn state_json(
    seq: u64,
    outputs: &[OutputDescription],
    workspaces: &[(OutputId, Vec<WorkspaceInfo>)],
    focused: Option<WindowId>,
    windows: &[WindowDescription],
    next: Option<WindowId>,
) -> Value {
    json!({
        "kind": "state",
        "seq": seq,
        "outputs": outputs.iter().map(output_json).collect::<Vec<Value>>(),
        "workspaces": workspaces_of_outputs(workspaces),
        "focused": focused.map(|window| window.0),
        "windows": windows.iter().map(window_json).collect::<Vec<Value>>(),
        "next": next.map(|window| window.0),
    })
}

/// A further page of a subscription's windows, as a page of `windows` gives it, its `kind`
/// `windows`.
pub(crate) fn windows_page_json(windows: &[WindowDescription], next: Option<WindowId>) -> Value {
    let mut page = windows_json(windows, next);
    page["kind"] = json!("windows");
    page
}

/// The message that ends a subscription's state: its events follow.
pub(crate) fn synced_json() -> Value {
    json!({ "kind": "synced" })
}

/// What a subscriber that fell off the log is told: how many events after its cursor the log
/// dropped, exactly. The state follows.
pub(crate) fn missed_json(count: u64) -> Value {
    json!({ "kind": "missed", "count": count })
}

/// The fields of the compositor's `event`, as MCP's `events` and a subscription give them, its
/// `seq`, `time_ns` and `kind` apart, which the seat's log adds (`log.rs`): `program`, a
/// `client_left`'s client's program, MCP's; `description`, an `output_added`'s or
/// `output_changed`'s output as described when the event is logged, null when it is not. A kind
/// this module does not know has no field: the log does not record it.
pub(crate) fn event_fields(
    event: &yuna_ipc::Event,
    program: Option<u64>,
    description: Option<&OutputDescription>,
) -> Value {
    use yuna_ipc::Event;
    match event {
        Event::WindowOpened {
            window,
            app_id,
            title,
            pid,
            shell,
            ..
        } => json!({
            "window": window.0, "app_id": app_id, "title": title, "pid": pid,
            "shell": shell.name(),
        }),
        Event::WindowClosed { window, .. }
        | Event::WindowUnresponsive { window, .. }
        | Event::WindowResponsive { window, .. } => json!({ "window": window.0 }),
        Event::WindowChanged {
            window,
            title,
            app_id,
            ..
        } => json!({ "window": window.0, "title": title, "app_id": app_id }),
        Event::WindowPlaced {
            window,
            output,
            workspace_id,
            workspace,
            place,
            ..
        } => json!({
            "window": window.0,
            "output": output.map(|output| output.0),
            "workspace_id": workspace_id.map(|workspace| workspace.0),
            "workspace": workspace,
            "place": place.map(rect_json),
        }),
        Event::WindowStateChanged {
            window,
            floating,
            fullscreen,
            minimised,
            ..
        } => json!({
            "window": window.0, "floating": floating, "fullscreen": fullscreen,
            "minimised": minimised,
        }),
        Event::Focus { window, .. } => json!({ "window": window.map(|window| window.0) }),
        Event::ClientLeft { pid, error, .. } => json!({
            "pid": pid,
            "program": program,
            "reason": if error.is_some() { "protocol_error" } else { "closed" },
            "error": error.as_ref().map(protocol_error_json),
        }),
        Event::ClientRefused { bound, refused, .. } => {
            json!({ "bound": bound, "refused": refused })
        }
        Event::OutputAdded { output, .. } | Event::OutputChanged { output, .. } => {
            json!({ "output": output.0, "description": description.map(output_json) })
        }
        Event::OutputRemoved { output, .. } => json!({ "output": output.0 }),
        // `workspace_id`, as `window_placed` and `windows` name a workspace's id: their
        // `workspace` is its name.
        Event::WorkspaceAdded {
            workspace_id,
            name,
            output,
            shown,
            ..
        }
        | Event::WorkspaceChanged {
            workspace_id,
            name,
            output,
            shown,
            ..
        } => json!({
            "workspace_id": workspace_id.0, "name": name, "output": output.0, "shown": shown,
        }),
        Event::WorkspaceRemoved { workspace_id, .. } => {
            json!({ "workspace_id": workspace_id.0 })
        }
        _ => json!({}),
    }
}

/// A protocol error a client was ended for: a `client_left`'s, and MCP's programs'.
pub(crate) fn protocol_error_json(error: &ProtocolError) -> Value {
    json!({
        "interface": error.interface,
        "object": error.object,
        "code": error.code,
        "message": error.message,
    })
}

/// What `add_output` and `configure_output` answer, MCP's `outputs create` and `configure` too:
/// the output, described; null when Yuna does not hold it.
pub(crate) fn output_answer_json(output: Option<&OutputDescription>) -> Value {
    json!({ "output": output.map(output_json) })
}

/// `focused`'s answer: the window the seat focuses, null for none.
pub(crate) fn focused_json(window: Option<&WindowDescription>) -> Value {
    json!({ "window": window.map(window_json) })
}

/// An output: its VRR range in Hz and the name of the monitor whose HDR colours it announces,
/// each null when it has none.
pub(crate) fn output_json(output: &OutputDescription) -> Value {
    let mode = &output.mode;
    json!({
        "id": output.id.0,
        "seat": output.seat.0,
        "name": output.name,
        "width": mode.width(),
        "height": mode.height(),
        "refresh_mhz": mode.refresh_millihertz(),
        "scale": mode.scale().get(),
        "vrr": mode.vrr_min().map(|min| json!({
            "min": min, "max": mode.rate(),
        })),
        "hdr": mode.hdr().map(|monitor| monitor.name),
        "logical": rect_json(output.rect),
    })
}

/// A window: where it is drawn, its place, its states.
pub(crate) fn window_json(window: &WindowDescription) -> Value {
    json!({
        "id": window.id.0,
        "seat": window.seat.0,
        "shell": window.shell.name(),
        "app_id": window.app_id,
        "title": window.title,
        "pid": window.pid,
        "output": window.output.map(|output| output.0),
        "workspace_id": window.workspace_id.map(|workspace| workspace.0),
        "workspace": window.workspace,
        "rect": window.rect.map(rect_json),
        "place": window.place.map(rect_json),
        "motion_ends_ns": window.motion_ends.map(|at| at.as_nanos() as u64),
        "focused": window.focused,
        "floating": window.floating,
        "fullscreen": window.fullscreen,
        "minimised": window.minimised,
        "unresponsive": window.unresponsive,
    })
}

/// A workspace, its name cut as a window's texts are.
fn workspace_json(workspace: &WorkspaceInfo) -> Value {
    json!({
        "id": workspace.id.0,
        "name": workspace.name.as_deref().map(crate::events::cut),
        "shown": workspace.shown,
        "windows": workspace.windows.iter().map(|window| window.0).collect::<Vec<u64>>(),
    })
}

/// A rectangle in logical units.
pub(crate) fn rect_json(rect: Rect) -> Value {
    json!({ "x": rect.x, "y": rect.y, "width": rect.w, "height": rect.h })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Asked, Unreadable> {
        read_request(line.as_bytes())
    }

    fn reason_of(line: &str) -> ErrorReason {
        match read(line) {
            Err(unreadable) => unreadable.reason,
            Ok(asked) => panic!("{line} was read: {asked:?}"),
        }
    }

    #[test]
    fn each_read_is_read_with_its_fields() {
        assert_eq!(
            read(r#"{"kind":"version"}"#),
            Ok(Asked::Read(Read::Version))
        );
        assert_eq!(
            read(r#" {"kind":"windows","after":3,"limit":2,"app_id":"a","pid":7}"#),
            Ok(Asked::Read(Read::Windows(WindowsAsk {
                after: Some(WindowId(3)),
                limit: Some(2),
                app_id: Some("a".to_owned()),
                pid: Some(7),
            })))
        );
        assert_eq!(
            read(r#"{"kind":"windows"}"#),
            Ok(Asked::Read(Read::Windows(WindowsAsk {
                after: None,
                limit: None,
                app_id: None,
                pid: None,
            })))
        );
    }

    /// Each kind of [`KINDS`] is one Yuna reads, never one it does not know, whatever its fields:
    /// alone, it is read as itself, or refused for a field it needs. No kind is listed twice.
    #[test]
    fn each_kind_is_read_never_unknown() {
        for (index, kind) in KINDS.iter().enumerate() {
            assert!(!KINDS[..index].contains(kind), "{kind} is listed twice");
            let line = json!({ "kind": kind }).to_string();
            match read(&line) {
                Ok(Asked::Read(read)) => assert_eq!(read.kind(), *kind),
                Ok(Asked::Command(command)) => assert_eq!(command_kind(&command), *kind),
                Ok(Asked::Subscribe(kinds)) => {
                    assert_eq!((*kind, kinds), ("subscribe", None));
                }
                Ok(Asked::Unknown) => panic!("{kind} is read as a kind Yuna does not know"),
                Err(unreadable) => {
                    assert_eq!(unreadable.reason, ErrorReason::MissingField, "{kind}");
                }
            }
        }
    }

    /// A subscription asks every kind by default, or the kinds it names; none, a kind Yuna does
    /// not know and MCP's own `program_exited` are refused as values out of their range.
    #[test]
    fn a_subscription_reads_the_kinds_it_names() {
        assert_eq!(read(r#"{"kind":"subscribe"}"#), Ok(Asked::Subscribe(None)));
        assert_eq!(
            read(r#"{"kind":"subscribe","kinds":["window_opened","output_added"]}"#),
            Ok(Asked::Subscribe(Some(vec![
                Kind::WindowOpened,
                Kind::OutputAdded
            ])))
        );
        assert_eq!(
            read(
                r#"{"kind":"subscribe","kinds":["workspace_added","workspace_changed","workspace_removed"]}"#
            ),
            Ok(Asked::Subscribe(Some(vec![
                Kind::WorkspaceAdded,
                Kind::WorkspaceChanged,
                Kind::WorkspaceRemoved
            ])))
        );
        for line in [
            r#"{"kind":"subscribe","kinds":[]}"#,
            r#"{"kind":"subscribe","kinds":["window_frobnicated"]}"#,
            r#"{"kind":"subscribe","kinds":["program_exited"]}"#,
            r#"{"kind":"subscribe","kinds":"window_opened"}"#,
        ] {
            assert_eq!(reason_of(line), ErrorReason::InvalidValue, "{line}");
        }
        assert_eq!(
            reason_of(r#"{"kind":"subscribe","after":3}"#),
            ErrorReason::UnknownField
        );
    }

    #[test]
    fn a_command_is_read_into_yuna_ipcs_command_and_named_back() {
        let cases = [
            (
                r#"{"kind":"set_floating_size","window":4,"width":640,"height":480}"#,
                Command::SetFloatingSize {
                    window: Some(WindowId(4)),
                    width: 640,
                    height: 480,
                },
            ),
            (
                r#"{"kind":"set_floating_size","width":640,"height":480}"#,
                Command::SetFloatingSize {
                    window: None,
                    width: 640,
                    height: 480,
                },
            ),
            (
                r#"{"kind":"focus","direction":"left"}"#,
                Command::Focus(Direction::Left),
            ),
            (
                r#"{"kind":"set_tiling","tiling":"dwindle"}"#,
                Command::SetTiling(Tiling::Dwindle),
            ),
            (
                r#"{"kind":"minimise","window":null}"#,
                Command::Minimise(None),
            ),
            (
                r#"{"kind":"configure_output","output":2,"rate":120.0}"#,
                Command::ConfigureOutput {
                    output: OutputId(2),
                    settings: output_settings(None, None, Some(120.0), None, None, None),
                },
            ),
        ];
        for (line, command) in cases {
            assert_eq!(read(line), Ok(Asked::Command(command.clone())), "{line}");
            let kind: Value = serde_json::from_str(line).expect("JSON");
            assert_eq!(command_kind(&command), kind["kind"], "{line}");
        }
    }

    /// A kind this revision does not know is a command it does not know, whatever its fields:
    /// a newer client's request, refused rather than unreadable.
    #[test]
    fn an_unknown_kind_is_unknown_whatever_its_fields() {
        assert_eq!(read(r#"{"kind":"frobnicate"}"#), Ok(Asked::Unknown));
        assert_eq!(
            read(r#"{"kind":"frobnicate","window":3,"x":[1]}"#),
            Ok(Asked::Unknown)
        );
    }

    #[test]
    fn what_cannot_be_read_says_why() {
        for (line, reason) in [
            ("", ErrorReason::Malformed),
            ("{", ErrorReason::Malformed),
            ("not json", ErrorReason::Malformed),
            (r#"["version"]"#, ErrorReason::Malformed),
            (r#""version""#, ErrorReason::Malformed),
            (r#"{"kind":"version"} trailing"#, ErrorReason::Malformed),
            (r#"{"kind":"version","x":1}"#, ErrorReason::UnknownField),
            (r#"{"kind":"windows","seat":2}"#, ErrorReason::UnknownField),
            (r#"{"kind":"focus_window"}"#, ErrorReason::MissingField),
            (r#"{"window":3}"#, ErrorReason::MissingField),
            (
                r#"{"kind":"focus_window","window":-1}"#,
                ErrorReason::InvalidValue,
            ),
            (
                r#"{"kind":"focus_window","window":"3"}"#,
                ErrorReason::InvalidValue,
            ),
            (
                r#"{"kind":"focus","direction":"Left"}"#,
                ErrorReason::InvalidValue,
            ),
            (r#"{"kind":7}"#, ErrorReason::InvalidValue),
            (
                r#"{"kind":"set_floating_size","width":4294967296,"height":1}"#,
                ErrorReason::InvalidValue,
            ),
        ] {
            assert_eq!(reason_of(line), reason, "{line}");
        }
    }

    #[test]
    fn a_pages_limit_is_one_to_the_bound() {
        let ask = |limit| WindowsAsk {
            after: None,
            limit,
            app_id: None,
            pid: None,
        };
        assert_eq!(ask(None).page_size(), Ok(MAX_WINDOWS_PER_PAGE));
        assert_eq!(ask(Some(1)).page_size(), Ok(1));
        assert_eq!(
            ask(Some(MAX_WINDOWS_PER_PAGE as u64)).page_size(),
            Ok(MAX_WINDOWS_PER_PAGE)
        );
        for bad in [0, MAX_WINDOWS_PER_PAGE as u64 + 1, u64::MAX] {
            assert_eq!(
                ask(Some(bad)).page_size().map_err(|error| error.reason),
                Err(ErrorReason::InvalidValue)
            );
        }
    }

    #[test]
    fn a_refusal_gives_its_reason_its_data_and_its_sentence() {
        let refusal = Refusal::WindowNotOnSeat(WindowId(7), yuna_types::SeatId(2));
        assert_eq!(
            refused_reply(&refusal),
            json!({ "refused": {
                "reason": "window_not_on_seat", "window": 7, "seat": 2,
                "message": "no window 7 on seat 2",
            }})
        );
        let nested = Refusal::OutputRefusedByLayout(Box::new(Refusal::InvalidValue));
        assert_eq!(
            refusal_json(&nested)["layout"],
            json!({ "reason": "invalid_value", "message": "a value is not finite or out of range" })
        );
    }

    /// Each reason has a name of its own, which reads back to it; a name this revision does not
    /// know reads as none.
    #[test]
    fn each_error_reason_is_named_once_and_read_back() {
        for (index, reason) in ErrorReason::ALL.iter().enumerate() {
            assert!(
                !ErrorReason::ALL[..index].contains(reason),
                "{reason:?} twice"
            );
            assert_eq!(ErrorReason::from_name(reason.name()), Some(*reason));
        }
        assert_eq!(ErrorReason::from_name("frobnicated"), None);
    }

    #[test]
    fn an_error_gives_its_reason_and_its_sentence() {
        let unreadable = Unreadable {
            reason: ErrorReason::LineTooLong,
            message: "too long".to_owned(),
        };
        assert_eq!(
            error_reply(&unreadable),
            json!({ "error": { "reason": "line_too_long", "message": "too long" } })
        );
    }
}
