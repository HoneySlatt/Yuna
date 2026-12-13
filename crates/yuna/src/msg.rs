//! `yuna msg`: asks a running Yuna through its IPC socket, and prints its answer
//! ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md),
//! [ADR-0184](../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
//!
//! A verb for each read, `version`, `outputs`, `workspaces`, `focused` and `windows`, which pages
//! through every window; `request`, which sends one request as written and prints its reply as it
//! came; `subscribe`, which prints a subscription's messages, a line each, until Yuna closes the
//! connection or the reader leaves; and `wait-window`, which subscribes to the windows' events
//! and answers once a window of an application id or a process is there
//! ([ADR-0182](../../../docs/adr/0182-the-ipcs-events-the-seats-log-read-by-a-cursor-the-state-first.md)).
//! Text for a person by default, one line for each output, workspace, window or message; `--json`
//! prints the reply as it came, and for `windows` one array of every page's windows.
//!
//! **The socket** is `YUNA_SOCKET`; else `yuna-N` in `XDG_RUNTIME_DIR` beside `WAYLAND_DISPLAY`'s
//! `wayland-N`; else none: it never guesses one, which could reach the owner's desktop.
//!
//! **Its exit status**: 0 when Yuna answered, for `wait-window` when the window was found; 1 when
//! it refused the request or could not read it, when it served no more connections, when the
//! answer could not be written, or when `wait-window`'s time ran out; 2 on a usage error, a blank
//! request among them, no socket, a connection that failed, a connection Yuna closed before
//! `wait-window` found its window, or a reply it cannot read. A reader that left early (`yuna msg
//! windows | head -1`) ends it quietly, as if all was written. When Yuna does not know a request
//! (`unknown_command`), or its reply cannot be read, a page of windows included, it asks Yuna's
//! `version` and says whose protocol is the older
//! ([ADR-0181](../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).
//!
//! **`wait-window`'s time** bounds the whole wait, however many reads it takes: each read is
//! given what is left of it. A time that rounds to no nanosecond, under half of one, is a usage
//! error; one past what the clock can count, some 292 billion years, is no limit.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yuna::ipc::ErrorReason;

/// The longest reply read: 32 MiB, three times the largest page of windows Yuna writes, 10 MB.
const MAX_REPLY: usize = 32 << 20;

/// What `yuna msg` is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// `--json`: the reply as it came, rather than text.
    pub json: bool,
    /// What to ask.
    pub verb: Verb,
}

/// The verb, and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Version,
    Outputs,
    Workspaces,
    Focused,
    /// Every window, of this application id and process when given.
    Windows {
        app_id: Option<String>,
        pid: Option<i32>,
    },
    /// One request, as written.
    Request(String),
    /// The seat's state, then its events, of these kinds when given.
    Subscribe(Vec<String>),
    /// A window of this application id and this process, those given, there or once it opens,
    /// waited for `timeout` at most, without end when none.
    WaitWindow {
        app_id: Option<String>,
        pid: Option<i32>,
        timeout: Option<Duration>,
    },
}

/// Reads the arguments that follow `msg`; a usage error says what is wrong.
pub fn read_arguments(arguments: &[OsString]) -> Result<Ask, String> {
    let mut arguments = arguments.iter();
    let mut json = false;
    let verb = loop {
        let Some(argument) = arguments.next() else {
            return Err(
                "msg needs a verb: version, outputs, workspaces, focused, windows, \
                        request, subscribe or wait-window"
                    .to_owned(),
            );
        };
        match argument.to_str() {
            Some("--json") if !json => json = true,
            Some("--json") => return Err("--json is given twice".to_owned()),
            Some(verb) => break verb,
            None => return Err(format!("msg: unknown verb {argument:?}")),
        }
    };
    let rest: Vec<&OsString> = arguments.collect();
    let alone = |verb: Verb| {
        if let Some(extra) = rest.first() {
            return Err(format!(
                "msg {}: unknown argument {extra:?}",
                name_of(&verb)
            ));
        }
        Ok(verb)
    };
    let verb = match verb {
        "version" => alone(Verb::Version)?,
        "outputs" => alone(Verb::Outputs)?,
        "workspaces" => alone(Verb::Workspaces)?,
        "focused" => alone(Verb::Focused)?,
        "windows" => read_windows(&rest)?,
        "subscribe" => {
            let kinds = rest
                .iter()
                .map(|kind| {
                    kind.to_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("msg subscribe: {kind:?} is not UTF-8"))
                })
                .collect::<Result<Vec<String>, String>>()?;
            Verb::Subscribe(kinds)
        }
        "wait-window" => read_wait_window(&rest)?,
        "request" => match rest.as_slice() {
            [request] => {
                let request = request
                    .to_str()
                    .ok_or_else(|| "msg request: the request is not UTF-8".to_owned())?;
                if request.contains('\n') {
                    return Err("msg request: a request is one line".to_owned());
                }
                // Yuna skips an empty line, and would never answer it; spaces alone are no
                // request either.
                if request.trim().is_empty() {
                    return Err("msg request: the request is blank".to_owned());
                }
                Verb::Request(request.to_owned())
            }
            _ => {
                return Err(
                    "msg request takes one request, such as '{\"kind\":\"version\"}'".to_owned(),
                );
            }
        },
        other => return Err(format!("msg: unknown verb {other:?}")),
    };
    Ok(Ask { json, verb })
}

/// `windows`' options: `--app-id ID` and `--pid PID`, each once.
fn read_windows(arguments: &[&OsString]) -> Result<Verb, String> {
    let mut app_id = None;
    let mut pid = None;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let flag = match argument.to_str() {
            Some(flag @ ("--app-id" | "--pid")) => flag,
            _ => return Err(format!("msg windows: unknown argument {argument:?}")),
        };
        let value = arguments
            .next()
            .ok_or_else(|| format!("msg windows: {flag} needs a value"))?;
        let value = value
            .to_str()
            .ok_or_else(|| format!("msg windows: {flag} {value:?} is not UTF-8"))?;
        match flag {
            "--app-id" if app_id.is_none() => app_id = Some(value.to_owned()),
            "--pid" if pid.is_none() => {
                let process = value
                    .parse::<i32>()
                    .ok()
                    .filter(|pid| *pid > 0)
                    .ok_or_else(|| format!("msg windows: {value:?} is not a process id"))?;
                pid = Some(process);
            }
            _ => return Err(format!("msg windows: {flag} is given twice")),
        }
    }
    Ok(Verb::Windows { app_id, pid })
}

/// `wait-window`'s options: `--app-id ID`, `--pid PID` and `--timeout SECONDS`, each once, the
/// first or the second at least.
fn read_wait_window(arguments: &[&OsString]) -> Result<Verb, String> {
    let mut app_id = None;
    let mut pid = None;
    let mut timeout = None;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let flag = match argument.to_str() {
            Some(flag @ ("--app-id" | "--pid" | "--timeout")) => flag,
            _ => return Err(format!("msg wait-window: unknown argument {argument:?}")),
        };
        let value = arguments
            .next()
            .ok_or_else(|| format!("msg wait-window: {flag} needs a value"))?;
        let value = value
            .to_str()
            .ok_or_else(|| format!("msg wait-window: {flag} {value:?} is not UTF-8"))?;
        match flag {
            "--app-id" if app_id.is_none() => app_id = Some(value.to_owned()),
            "--pid" if pid.is_none() => {
                let process = value
                    .parse::<i32>()
                    .ok()
                    .filter(|pid| *pid > 0)
                    .ok_or_else(|| format!("msg wait-window: {value:?} is not a process id"))?;
                pid = Some(process);
            }
            "--timeout" if timeout.is_none() => {
                // Counted in nanoseconds, rounded: a time that rounds to none would end the
                // wait before it began.
                let seconds = value
                    .parse::<f64>()
                    .ok()
                    .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                    .filter(|duration| !duration.is_zero())
                    .ok_or_else(|| {
                        format!(
                            "msg wait-window: {value:?} is not a number of seconds, one \
                             nanosecond at least"
                        )
                    })?;
                timeout = Some(seconds);
            }
            _ => return Err(format!("msg wait-window: {flag} is given twice")),
        }
    }
    if app_id.is_none() && pid.is_none() {
        return Err("msg wait-window needs --app-id ID, --pid PID or both".to_owned());
    }
    Ok(Verb::WaitWindow {
        app_id,
        pid,
        timeout,
    })
}

/// The verb's name, for a message.
fn name_of(verb: &Verb) -> &'static str {
    match verb {
        Verb::Version => "version",
        Verb::Outputs => "outputs",
        Verb::Workspaces => "workspaces",
        Verb::Focused => "focused",
        Verb::Windows { .. } => "windows",
        Verb::Request(_) => "request",
        Verb::Subscribe(_) => "subscribe",
        Verb::WaitWindow { .. } => "wait-window",
    }
}

/// The socket to ask: `yuna_socket`, `YUNA_SOCKET`'s value; else `yuna-N` in `runtime_dir`,
/// `XDG_RUNTIME_DIR`, beside `wayland_display`'s `wayland-N`; else none, and why. An empty
/// variable is one not set.
pub fn socket_path(
    yuna_socket: Option<OsString>,
    runtime_dir: Option<OsString>,
    wayland_display: Option<OsString>,
) -> Result<PathBuf, String> {
    let set = |value: Option<OsString>| value.filter(|value| !value.is_empty());
    if let Some(socket) = set(yuna_socket) {
        return Ok(PathBuf::from(socket));
    }
    let Some(display) = set(wayland_display) else {
        return Err(
            "no socket to ask: set YUNA_SOCKET to the path yuna --headless printed, or \
             WAYLAND_DISPLAY and XDG_RUNTIME_DIR; yuna msg guesses none"
                .to_owned(),
        );
    };
    let Some(runtime_dir) = set(runtime_dir).map(PathBuf::from) else {
        return Err(
            "WAYLAND_DISPLAY is set but not XDG_RUNTIME_DIR: set YUNA_SOCKET to the path \
             yuna --headless printed"
                .to_owned(),
        );
    };
    if !runtime_dir.is_absolute() {
        return Err(format!(
            "XDG_RUNTIME_DIR is {runtime_dir:?}, not an absolute path: set YUNA_SOCKET"
        ));
    }
    let name = yuna::ipc::socket_name_beside(&display).ok_or_else(|| {
        format!(
            "WAYLAND_DISPLAY is {display:?}, not wayland-N, so no yuna-N goes beside it: set \
             YUNA_SOCKET to the path yuna --headless printed"
        )
    })?;
    Ok(runtime_dir.join(name))
}

/// What Yuna answered.
#[derive(Debug, Clone, PartialEq)]
enum Reply {
    Ok(Value),
    Refused(Value),
    Error(Value),
    /// Not JSON, or none of the three.
    Unreadable,
}

impl Reply {
    fn of(line: &str) -> Reply {
        let Ok(Value::Object(mut reply)) = serde_json::from_str::<Value>(line) else {
            return Reply::Unreadable;
        };
        if let Some(answer) = reply.remove("ok") {
            Reply::Ok(answer)
        } else if let Some(refused) = reply.remove("refused") {
            Reply::Refused(refused)
        } else if let Some(error) = reply.remove("error") {
            Reply::Error(error)
        } else {
            Reply::Unreadable
        }
    }
}

/// How the exchange ended, which gives the exit status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Answered,
    /// Refused, or not read by Yuna.
    Failed,
    /// `wait-window`'s time ran out, no window found.
    TimedOut,
    /// No socket, a connection that failed, or a reply that cannot be read.
    Broken,
}

impl Outcome {
    fn exit_code(self) -> ExitCode {
        match self {
            Outcome::Answered => ExitCode::SUCCESS,
            Outcome::Failed | Outcome::TimedOut => ExitCode::from(1),
            Outcome::Broken => ExitCode::from(2),
        }
    }
}

/// A connection to Yuna's socket: one request, then its reply, in turn.
struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Connection {
    /// Sends `request`, one line, and reads its reply's line; why it could not, otherwise. A
    /// request that cannot be sent still has the line Yuna wrote before it closed the
    /// connection, `too_many_connections`, read when there is one.
    fn exchange(&mut self, request: &str) -> Result<String, String> {
        let mut line = Vec::with_capacity(request.len() + 1);
        line.extend_from_slice(request.as_bytes());
        line.push(b'\n');
        if let Err(error) = self.writer.write_all(&line) {
            return self
                .reply()
                .map_err(|_| format!("the request could not be sent: {error}"));
        }
        self.reply()
    }

    /// Reads one reply's line; why it could not, otherwise.
    fn reply(&mut self) -> Result<String, String> {
        match self.next_line() {
            Ok(Some(line)) => Ok(line),
            Ok(None) => Err("Yuna closed the connection without a reply".to_owned()),
            Err(Unread::TimedOut) => Err("the reply did not come in time".to_owned()),
            Err(Unread::Failed(reason)) => Err(reason),
        }
    }

    /// Reads one line Yuna wrote, a reply or a subscription's message, waiting as long as it
    /// takes: none when Yuna closed the connection between two lines.
    fn next_line(&mut self) -> Result<Option<String>, Unread> {
        self.next_line_by(None)
    }

    /// Reads one line Yuna wrote by `deadline`, without one as long as it takes: none when Yuna
    /// closed the connection between two lines. The deadline bounds the whole line, however many
    /// reads it takes: each read waits for what is left of it, so that a line that trickles in
    /// never stretches the wait. A line already read whole is given even past the deadline.
    fn next_line_by(&mut self, deadline: Option<Instant>) -> Result<Option<String>, Unread> {
        let mut line = Vec::new();
        loop {
            if self.reader.buffer().is_empty() {
                self.wait_by(deadline)?;
            }
            let read = match self.reader.fill_buf() {
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                // The time a read was given ran out: the deadline's check says whether to read
                // again.
                Err(error)
                    if deadline.is_some()
                        && matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(Unread::Failed(format!(
                        "the reply could not be read: {error}"
                    )));
                }
            };
            if read.is_empty() {
                if line.is_empty() {
                    return Ok(None);
                }
                return Err(Unread::Failed(
                    "the connection ended inside a reply".to_owned(),
                ));
            }
            // A line of MAX_REPLY bytes and its newline at most.
            let room = MAX_REPLY + 1 - line.len();
            let looked_at = &read[..read.len().min(room)];
            let end = looked_at.iter().position(|&byte| byte == b'\n');
            let taken = end.map_or(looked_at.len(), |end| end + 1);
            line.extend_from_slice(&looked_at[..taken]);
            self.reader.consume(taken);
            if end.is_some() {
                break;
            }
            if line.len() > MAX_REPLY {
                return Err(Unread::Failed(format!(
                    "a reply is {MAX_REPLY} bytes at most"
                )));
            }
        }
        line.pop();
        String::from_utf8(line)
            .map(Some)
            .map_err(|_| Unread::Failed("the reply is not UTF-8".to_owned()))
    }

    /// Gives the next read what is left until `deadline`, as long as it takes without one; timed
    /// out once it has passed.
    fn wait_by(&mut self, deadline: Option<Instant>) -> Result<(), Unread> {
        let left = match deadline {
            None => None,
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(Unread::TimedOut);
                }
                Some(left)
            }
        };
        self.reader
            .get_ref()
            .set_read_timeout(left)
            .map_err(|error| Unread::Failed(format!("a read's time limit: {error}")))
    }

    /// Sends `request` and reads its reply, as JSON.
    fn ask(&mut self, request: &Value) -> Result<(String, Reply), String> {
        let line = self.exchange(&request.to_string())?;
        let reply = Reply::of(&line);
        Ok((line, reply))
    }
}

/// Why a line could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Unread {
    /// Its time limit passed first.
    TimedOut,
    /// The connection failed, or the line cannot be read: why.
    Failed(String),
}

/// Runs `ask` against the socket the environment names, printing what it answered; returns the
/// exit status.
pub fn run(ask: &Ask) -> ExitCode {
    let path = match socket_path(
        std::env::var_os("YUNA_SOCKET"),
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("WAYLAND_DISPLAY"),
    ) {
        Ok(path) => path,
        Err(reason) => {
            tell(&reason);
            return Outcome::Broken.exit_code();
        }
    };
    let stream = UnixStream::connect(&path).and_then(|stream| Ok((stream.try_clone()?, stream)));
    let (reading, writer) = match stream {
        Ok(stream) => stream,
        Err(error) => {
            tell(&format!("cannot connect to {}: {error}", path.display()));
            return Outcome::Broken.exit_code();
        }
    };
    let mut connection = Connection {
        reader: BufReader::new(reading),
        writer,
    };
    let mut output = Printed {
        output: io::stdout().lock(),
        failure: None,
    };
    let outcome = match &ask.verb {
        Verb::Windows { app_id, pid } => {
            windows(&mut connection, ask.json, app_id, *pid, &mut output)
        }
        Verb::Subscribe(kinds) => subscribe(&mut connection, ask.json, kinds, &mut output),
        Verb::WaitWindow {
            app_id,
            pid,
            timeout,
        } => {
            let wanted = Wanted {
                app_id: app_id.clone(),
                pid: *pid,
            };
            wait_window(
                &mut connection,
                &path,
                ask.json,
                &wanted,
                *timeout,
                &mut output,
            )
        }
        verb => one_request(&mut connection, ask.json, verb, &mut output),
    };
    match output.failure {
        None => outcome.exit_code(),
        // The reader left: what it did not read is its choice.
        Some(error) if error.kind() == io::ErrorKind::BrokenPipe => outcome.exit_code(),
        Some(error) => {
            tell(&format!("cannot write the answer: {error}"));
            match outcome {
                Outcome::Answered => Outcome::Failed.exit_code(),
                outcome => outcome.exit_code(),
            }
        }
    }
}

/// Standard output, and its first failure: nothing more is written after it.
struct Printed<W: Write> {
    output: W,
    failure: Option<io::Error>,
}

impl<W: Write> Printed<W> {
    /// Writes `text` and a newline.
    fn line(&mut self, text: &str) {
        if self.failure.is_some() {
            return;
        }
        let written = self
            .output
            .write_all(text.as_bytes())
            .and_then(|()| self.output.write_all(b"\n"))
            .and_then(|()| self.output.flush());
        if let Err(error) = written {
            self.failure = Some(error);
        }
    }
}

/// Asks `verb`'s one request, and prints its answer.
fn one_request(
    connection: &mut Connection,
    json: bool,
    verb: &Verb,
    output: &mut Printed<impl Write>,
) -> Outcome {
    let (line, reply) = match verb {
        Verb::Request(request) => match connection.exchange(request) {
            Ok(line) => {
                let reply = Reply::of(&line);
                (line, reply)
            }
            Err(reason) => return broken(&reason),
        },
        verb => match connection.ask(&json!({ "kind": name_of(verb) })) {
            Ok(answered) => answered,
            Err(reason) => return broken(&reason),
        },
    };
    let raw = json || matches!(verb, Verb::Request(_));
    if raw {
        output.line(&line);
    }
    let Reply::Ok(answer) = reply else {
        // A `subscribe` sent as a request: its first message, printed as it came, answers it.
        if matches!(verb, Verb::Request(_)) && is_stream_message(&line) {
            return Outcome::Answered;
        }
        return not_answered(connection, &reply);
    };
    if !raw {
        let text = match verb {
            Verb::Version => version_text(&answer),
            Verb::Outputs => outputs_text(&answer),
            Verb::Workspaces => workspaces_text(&answer),
            Verb::Focused => match answer.get("window") {
                Some(window) if window.is_object() => window_text(window),
                _ => "no window is focused".to_owned(),
            },
            // `windows` pages in `windows`, the stream's verbs read their own; a request's reply
            // is printed as it came.
            Verb::Windows { .. }
            | Verb::Request(_)
            | Verb::Subscribe(_)
            | Verb::WaitWindow { .. } => String::new(),
        };
        if !text.is_empty() {
            output.line(&text);
        }
    }
    Outcome::Answered
}

/// Asks every page of windows, and prints them: with `json`, as one array.
fn windows(
    connection: &mut Connection,
    json: bool,
    app_id: &Option<String>,
    pid: Option<i32>,
    output: &mut Printed<impl Write>,
) -> Outcome {
    // The last page's reply as it came, printed with `--json` when Yuna did not answer it.
    let mut last_line = None;
    let paged = every_window(app_id, pid, |request| {
        let (line, reply) = connection.ask(request)?;
        last_line = Some(line);
        Ok(reply)
    });
    let print_last = |output: &mut Printed<_>| {
        if json && let Some(line) = &last_line {
            output.line(line);
        }
    };
    let windows = match paged {
        Ok(windows) => windows,
        Err(Paging::Broken(reason)) => return broken(&reason),
        Err(Paging::Unreadable(reason)) => {
            print_last(output);
            return cannot_read(connection, &reason);
        }
        Err(Paging::NotAnswered(reply)) => {
            print_last(output);
            return not_answered(connection, &reply);
        }
    };
    if json {
        output.line(&Value::Array(windows).to_string());
    } else {
        for window in &windows {
            output.line(&window_text(window));
        }
    }
    Outcome::Answered
}

/// Why paging stopped before its end.
#[derive(Debug, PartialEq)]
enum Paging {
    /// The connection failed, or the pages' cursor went back.
    Broken(String),
    /// A page cannot be read, as another revision of the protocol may write it.
    Unreadable(String),
    /// Yuna refused a page, or could not read its request.
    NotAnswered(Reply),
}

/// Every window, of `app_id` and `pid` when given, page after page, each asked with `ask` from
/// the last one's `next`, until a page has none. A `next` that does not move forward stops it:
/// paging never loops.
fn every_window(
    app_id: &Option<String>,
    pid: Option<i32>,
    mut ask: impl FnMut(&Value) -> Result<Reply, String>,
) -> Result<Vec<Value>, Paging> {
    let mut windows = Vec::new();
    let mut after: Option<u64> = None;
    loop {
        let mut request = json!({ "kind": "windows" });
        if let Some(app_id) = app_id {
            request["app_id"] = json!(app_id);
        }
        if let Some(pid) = pid {
            request["pid"] = json!(pid);
        }
        if let Some(after) = after {
            request["after"] = json!(after);
        }
        let page = match ask(&request).map_err(Paging::Broken)? {
            Reply::Ok(page) => page,
            Reply::Unreadable => {
                return Err(Paging::Unreadable("Yuna's reply cannot be read".to_owned()));
            }
            reply => return Err(Paging::NotAnswered(reply)),
        };
        let Some(Value::Array(listed)) = page.get("windows") else {
            return Err(Paging::Unreadable(
                "Yuna's page of windows lists none".to_owned(),
            ));
        };
        windows.extend(listed.iter().cloned());
        match page.get("next").and_then(Value::as_u64) {
            None => return Ok(windows),
            Some(next) if after.is_some_and(|after| next <= after) => {
                return Err(Paging::Broken(format!(
                    "a page's next, {next}, does not move past the last one's"
                )));
            }
            Some(next) => after = Some(next),
        }
    }
}

/// Whether `line` is a subscription's message: an object with its `kind`.
fn is_stream_message(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .is_ok_and(|message| message.get("kind").is_some_and(Value::is_string))
}

/// Subscribes, to `kinds` when given, and prints each message of the stream as one line: as it
/// came with `json`, else as text; until Yuna closes the connection, or the reader leaves.
fn subscribe(
    connection: &mut Connection,
    json: bool,
    kinds: &[String],
    output: &mut Printed<impl Write>,
) -> Outcome {
    let mut request = json!({ "kind": "subscribe" });
    if !kinds.is_empty() {
        request["kinds"] = json!(kinds);
    }
    let mut line = match connection.exchange(&request.to_string()) {
        Ok(line) => line,
        Err(reason) => return broken(&reason),
    };
    // A refusal or an error ends it at once; a stream's messages have their `kind`.
    let refused = Reply::of(&line);
    if matches!(refused, Reply::Refused(_) | Reply::Error(_)) {
        if json {
            output.line(&line);
        }
        return not_answered(connection, &refused);
    }
    loop {
        let message = match serde_json::from_str::<Value>(&line) {
            Ok(message @ Value::Object(_)) => message,
            _ => {
                if json {
                    output.line(&line);
                }
                return cannot_read(connection, "Yuna's message cannot be read");
            }
        };
        if json {
            output.line(&line);
        } else {
            output.line(&message_text(&message));
        }
        if output.failure.is_some() {
            return Outcome::Answered;
        }
        line = match connection.next_line() {
            Ok(Some(line)) => line,
            Ok(None) => return Outcome::Answered,
            Err(Unread::TimedOut) => return broken("the stream stopped"),
            Err(Unread::Failed(reason)) => return broken(&reason),
        };
    }
}

/// What `wait-window` waits for: a window of this application id and this process, those
/// given.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    app_id: Option<String>,
    pid: Option<i32>,
}

impl Wanted {
    /// Whether a window of `app_id` and process `pid`, as Yuna gives them, is wanted.
    fn matches(&self, app_id: Option<&Value>, pid: Option<&Value>) -> bool {
        let app_id_matches = self
            .app_id
            .as_deref()
            .is_none_or(|wanted| app_id.and_then(Value::as_str) == Some(wanted));
        let pid_matches = self
            .pid
            .is_none_or(|wanted| pid.and_then(Value::as_i64) == Some(i64::from(wanted)));
        app_id_matches && pid_matches
    }
}

/// What a subscription's messages tell `wait-window` of its windows: each window's process, so
/// that one whose application id changes is matched with it; and the window found.
#[derive(Debug, Default)]
struct Watched {
    /// Each window's process, by id, as the state, its pages and `window_opened` gave it.
    pids: HashMap<u64, Value>,
}

/// A window `wait-window` found: its id, and its description when a state or a page gave it.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    id: u64,
    described: Option<Value>,
    /// The message that told it, as it came.
    line: String,
}

impl Watched {
    /// Reads `message`, `line` as it came: the window it holds that `wanted` matches, if one.
    fn read(&mut self, wanted: &Wanted, message: &Value, line: &str) -> Option<Found> {
        let found = |id: Option<u64>, described: Option<&Value>| {
            id.map(|id| Found {
                id,
                described: described.cloned(),
                line: line.to_owned(),
            })
        };
        match message.get("kind").and_then(Value::as_str) {
            Some("state" | "windows") => {
                if message.get("kind").and_then(Value::as_str) == Some("state") {
                    self.pids.clear();
                }
                let windows = message.get("windows").and_then(Value::as_array);
                for window in windows.into_iter().flatten() {
                    let id = window.get("id").and_then(Value::as_u64);
                    if let Some(id) = id {
                        let pid = window.get("pid").cloned().unwrap_or(Value::Null);
                        self.pids.insert(id, pid);
                    }
                    if wanted.matches(window.get("app_id"), window.get("pid")) {
                        return found(id, Some(window));
                    }
                }
                None
            }
            Some("window_opened") => {
                let id = message.get("window").and_then(Value::as_u64);
                if let Some(id) = id {
                    let pid = message.get("pid").cloned().unwrap_or(Value::Null);
                    self.pids.insert(id, pid);
                }
                wanted
                    .matches(message.get("app_id"), message.get("pid"))
                    .then(|| found(id, None))
                    .flatten()
            }
            Some("window_changed") => {
                let id = message.get("window").and_then(Value::as_u64)?;
                let pid = self.pids.get(&id);
                wanted
                    .matches(message.get("app_id"), pid)
                    .then(|| found(Some(id), None))
                    .flatten()
            }
            Some("window_closed") => {
                if let Some(id) = message.get("window").and_then(Value::as_u64) {
                    self.pids.remove(&id);
                }
                None
            }
            _ => None,
        }
    }
}

/// Subscribes to the windows' events and answers once a window `wanted` matches is there: in
/// the state or its pages at once, or once it opens, or once its application id becomes the one
/// asked; within `timeout` when given. Prints its id, or with `json` the window as `windows`
/// gives it: from the state or a page, or asked of Yuna on another connection to `path` once it
/// opened, and if it closed meanwhile the event that told it as it came.
fn wait_window(
    connection: &mut Connection,
    path: &Path,
    json: bool,
    wanted: &Wanted,
    timeout: Option<Duration>,
    output: &mut Printed<impl Write>,
) -> Outcome {
    let deadline = deadline_after(Instant::now(), timeout);
    let mut kinds = vec!["window_opened", "window_closed"];
    if wanted.app_id.is_some() {
        kinds.push("window_changed");
    }
    let request = json!({ "kind": "subscribe", "kinds": kinds });
    let sent = connection
        .writer
        .write_all(format!("{request}\n").as_bytes());
    if let Err(error) = sent {
        return broken(&format!("the request could not be sent: {error}"));
    }
    let mut watched = Watched::default();
    let mut first = true;
    let found = loop {
        let line = match connection.next_line_by(deadline) {
            Ok(Some(line)) => line,
            Ok(None) if first => return broken("Yuna closed the connection without a reply"),
            Ok(None) => return broken("Yuna closed the connection before the window came"),
            Err(unread) => return waited_in_vain(wanted, timeout, &unread),
        };
        if std::mem::take(&mut first) {
            let refused = Reply::of(&line);
            if matches!(refused, Reply::Refused(_) | Reply::Error(_)) {
                return not_answered(connection, &refused);
            }
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            return cannot_read(connection, "Yuna's message cannot be read");
        };
        if let Some(found) = watched.read(wanted, &message, &line) {
            break found;
        }
    };
    if !json {
        output.line(&found.id.to_string());
        return Outcome::Answered;
    }
    let described = found
        .described
        .clone()
        .or_else(|| describe_window(path, found.id));
    match described {
        Some(window) => output.line(&window.to_string()),
        None => output.line(&found.line),
    }
    Outcome::Answered
}

/// When a wait of `timeout` that starts at `start` ends: never without a timeout, and never for
/// one past what an `Instant` can hold, which no wait reaches.
fn deadline_after(start: Instant, timeout: Option<Duration>) -> Option<Instant> {
    timeout.and_then(|timeout| start.checked_add(timeout))
}

/// Why `wait-window` stops without its window: its time ran out, or the connection failed.
fn waited_in_vain(wanted: &Wanted, timeout: Option<Duration>, unread: &Unread) -> Outcome {
    match unread {
        Unread::TimedOut => {
            let mut what = Vec::new();
            if let Some(app_id) = &wanted.app_id {
                what.push(format!("of application id {app_id:?}"));
            }
            if let Some(pid) = wanted.pid {
                what.push(format!("of process {pid}"));
            }
            let seconds = timeout.map_or(0.0, |timeout| timeout.as_secs_f64());
            tell(&format!(
                "no window {} came in {seconds} s",
                what.join(" and ")
            ));
            Outcome::TimedOut
        }
        Unread::Failed(reason) => broken(reason),
    }
}

/// Window `id` as `windows` gives it, asked of Yuna on a connection of its own to `path`: none
/// when it closed, or when that fails.
fn describe_window(path: &Path, id: u64) -> Option<Value> {
    let stream = UnixStream::connect(path).ok()?;
    let mut connection = Connection {
        reader: BufReader::new(stream.try_clone().ok()?),
        writer: stream,
    };
    let mut request = json!({ "kind": "windows", "limit": 1 });
    if let Some(before) = id.checked_sub(1) {
        request["after"] = json!(before);
    }
    let (_, reply) = connection.ask(&request).ok()?;
    let Reply::Ok(page) = reply else {
        return None;
    };
    let window = page.get("windows")?.as_array()?.first()?;
    (window.get("id").and_then(Value::as_u64) == Some(id)).then(|| window.clone())
}

/// A subscription's message as one line of text: its kind first, then what it tells.
fn message_text(message: &Value) -> String {
    let count = |key: &str| {
        message
            .get(key)
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    let more = |message: &Value| {
        if message.get("next").is_some_and(Value::is_u64) {
            ", more windows follow"
        } else {
            ""
        }
    };
    match message.get("kind").and_then(Value::as_str) {
        Some("state") => {
            let workspaces: usize = message
                .get("workspaces")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|output| {
                    output
                        .get("workspaces")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
                })
                .sum();
            format!(
                "state at event {}: {} outputs, {workspaces} workspaces, {} windows, window {} \
                 focused{}",
                number(message, "seq"),
                count("outputs"),
                count("windows"),
                quoted(message.get("focused")),
                more(message)
            )
        }
        Some("windows") => format!("{} windows more{}", count("windows"), more(message)),
        Some("synced") => "synced: the events follow".to_owned(),
        Some("missed") => format!(
            "missed {} events: the state follows",
            number(message, "count")
        ),
        kind => {
            let fields: Vec<String> = message
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, _)| !matches!(key.as_str(), "kind" | "seq" | "time_ns"))
                .map(|(key, value)| format!("{key} {value}"))
                .collect();
            format!(
                "{} {}: {}",
                kind.unwrap_or("?"),
                number(message, "seq"),
                fields.join(", ")
            )
        }
    }
}

/// Says why Yuna did not answer, and, when it does not know the request or its reply cannot be
/// read, whose protocol is the older.
fn not_answered(connection: &mut Connection, reply: &Reply) -> Outcome {
    let message = |told: &Value| {
        told.get("message")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_owned()
    };
    match reply {
        Reply::Refused(refused) => {
            tell(&format!("Yuna refused: {}", message(refused)));
            if refused.get("reason").and_then(Value::as_str) == Some("unknown_command") {
                tell(&compare_protocols(connection));
            }
            Outcome::Failed
        }
        Reply::Error(error) => {
            let reason = error
                .get("reason")
                .and_then(Value::as_str)
                .and_then(ErrorReason::from_name);
            let what = match reason {
                Some(ErrorReason::TooManyConnections) => "Yuna refused the connection",
                Some(
                    ErrorReason::Malformed
                    | ErrorReason::UnknownField
                    | ErrorReason::MissingField
                    | ErrorReason::InvalidValue
                    | ErrorReason::LineTooLong,
                ) => "Yuna could not read the request",
                None => "Yuna answered an error",
            };
            tell(&format!("{what}: {}", message(error)));
            Outcome::Failed
        }
        Reply::Unreadable => cannot_read(connection, "Yuna's reply cannot be read"),
        Reply::Ok(_) => Outcome::Answered,
    }
}

/// Says why Yuna's reply cannot be read, and whose protocol is the older.
fn cannot_read(connection: &mut Connection, reason: &str) -> Outcome {
    tell(reason);
    tell(&compare_protocols(connection));
    Outcome::Broken
}

/// Asks Yuna's `version`, and says how its protocol stands beside this program's.
fn compare_protocols(connection: &mut Connection) -> String {
    let theirs = match connection.ask(&json!({ "kind": "version" })) {
        Ok((_, Reply::Ok(version))) => version.get("protocol").and_then(Value::as_u64),
        _ => None,
    };
    protocols_compared(theirs, u64::from(yuna::ipc::PROTOCOL))
}

/// How Yuna's protocol revision, `theirs`, stands beside `ours`, yuna msg's.
fn protocols_compared(theirs: Option<u64>, ours: u64) -> String {
    match theirs {
        None => "Yuna's protocol revision could not be read".to_owned(),
        Some(theirs) if theirs < ours => format!(
            "Yuna's protocol, revision {theirs}, is older than yuna msg's, {ours}: the Yuna that \
             runs is older than this yuna msg; ask it with its own build's"
        ),
        Some(theirs) if theirs > ours => format!(
            "Yuna's protocol, revision {theirs}, is newer than yuna msg's, {ours}: this yuna msg \
             is older than the Yuna that runs; use its own build's"
        ),
        Some(_) => format!(
            "Yuna's protocol is yuna msg's own, revision {ours}: neither knows this request"
        ),
    }
}

/// The exchange broke: says why.
fn broken(reason: &str) -> Outcome {
    tell(reason);
    Outcome::Broken
}

/// Writes a message to standard error. If that fails too, the exit status alone tells.
fn tell(message: &str) {
    let _ = writeln!(io::stderr().lock(), "yuna msg: {message}");
}

/// A JSON value as text: a string quoted and escaped, so that a line stays one line; `-` for
/// none.
fn quoted(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "-".to_owned(),
        Some(value) => value.to_string(),
    }
}

/// A number from `value`'s field `key`, as text; `?` when it has none.
fn number(value: &Value, key: &str) -> String {
    value
        .get(key)
        .filter(|number| number.is_number())
        .map_or_else(|| "?".to_owned(), Value::to_string)
}

fn version_text(answer: &Value) -> String {
    format!(
        "yuna {}, protocol {}",
        answer.get("version").and_then(Value::as_str).unwrap_or("?"),
        number(answer, "protocol")
    )
}

/// One line for each output.
fn outputs_text(answer: &Value) -> String {
    let outputs = answer.get("outputs").and_then(Value::as_array);
    let lines: Vec<String> = outputs
        .into_iter()
        .flatten()
        .map(|output| {
            let hertz = output
                .get("refresh_mhz")
                .and_then(Value::as_u64)
                .map_or_else(|| "?".to_owned(), |mhz| format!("{}", mhz as f64 / 1000.0));
            let mut line = format!(
                "output {} {}: {}x{} at {hertz} Hz, scale {}",
                number(output, "id"),
                output.get("name").and_then(Value::as_str).unwrap_or("?"),
                number(output, "width"),
                number(output, "height"),
                number(output, "scale"),
            );
            if let Some(logical) = output.get("logical") {
                line += &format!(
                    ", logical {}x{} at {},{}",
                    number(logical, "width"),
                    number(logical, "height"),
                    number(logical, "x"),
                    number(logical, "y")
                );
            }
            if let Some(vrr) = output.get("vrr").filter(|vrr| vrr.is_object()) {
                line += &format!(", vrr {} to {} Hz", number(vrr, "min"), number(vrr, "max"));
            }
            if let Some(hdr) = output.get("hdr").and_then(Value::as_str) {
                line += &format!(", hdr as {hdr}");
            }
            line
        })
        .collect();
    lines.join("\n")
}

/// One line for each workspace, its output first.
fn workspaces_text(answer: &Value) -> String {
    let mut lines = Vec::new();
    for output in answer
        .get("outputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for workspace in output
            .get("workspaces")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let windows = workspace
                .get("windows")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let mut line = format!(
                "output {}, workspace {} {}: {windows} windows",
                number(output, "output"),
                number(workspace, "id"),
                quoted(workspace.get("name")),
            );
            if workspace.get("shown").and_then(Value::as_bool) == Some(true) {
                line += ", shown";
            }
            lines.push(line);
        }
    }
    lines.join("\n")
}

/// One line for a window: its id, application id, title, process, where it is, its states.
fn window_text(window: &Value) -> String {
    let mut line = format!(
        "window {}: {} {} pid {}",
        number(window, "id"),
        quoted(window.get("app_id")),
        quoted(window.get("title")),
        quoted(window.get("pid")),
    );
    if let Some(output) = window.get("output").filter(|output| output.is_number()) {
        line += &format!(", output {output}");
    }
    if let Some(workspace) = window.get("workspace_id").filter(|id| id.is_number()) {
        line += &format!(
            ", workspace {workspace} {}",
            quoted(window.get("workspace"))
        );
    }
    if let Some(place) = window.get("place").filter(|place| place.is_object()) {
        line += &format!(
            ", {}x{} at {},{}",
            number(place, "width"),
            number(place, "height"),
            number(place, "x"),
            number(place, "y")
        );
    }
    for state in [
        "focused",
        "floating",
        "fullscreen",
        "minimised",
        "unresponsive",
    ] {
        if window.get(state).and_then(Value::as_bool) == Some(true) {
            line += ", ";
            line += state;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &[&str]) -> Result<Ask, String> {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        read_arguments(&arguments)
    }

    fn os(text: &str) -> Option<OsString> {
        Some(OsString::from(text))
    }

    #[test]
    fn each_verb_is_read_with_its_arguments() {
        let ask = |json, verb| Ok(Ask { json, verb });
        assert_eq!(read(&["version"]), ask(false, Verb::Version));
        assert_eq!(read(&["--json", "outputs"]), ask(true, Verb::Outputs));
        assert_eq!(read(&["workspaces"]), ask(false, Verb::Workspaces));
        assert_eq!(read(&["focused"]), ask(false, Verb::Focused));
        assert_eq!(
            read(&["windows", "--pid", "42", "--app-id", "foot"]),
            ask(
                false,
                Verb::Windows {
                    app_id: Some("foot".to_owned()),
                    pid: Some(42)
                }
            )
        );
        assert_eq!(
            read(&["--json", "request", r#"{"kind":"version"}"#]),
            ask(true, Verb::Request(r#"{"kind":"version"}"#.to_owned()))
        );
        assert_eq!(
            read(&["subscribe"]),
            ask(false, Verb::Subscribe(Vec::new()))
        );
        // Kinds are Yuna's to read: a newer Yuna's are passed on.
        assert_eq!(
            read(&["--json", "subscribe", "window_opened", "window_frobnicated"]),
            ask(
                true,
                Verb::Subscribe(vec![
                    "window_opened".to_owned(),
                    "window_frobnicated".to_owned()
                ])
            )
        );
        assert_eq!(
            read(&["wait-window", "--app-id", "foot", "--timeout", "2.5"]),
            ask(
                false,
                Verb::WaitWindow {
                    app_id: Some("foot".to_owned()),
                    pid: None,
                    timeout: Some(Duration::from_millis(2500)),
                }
            )
        );
        assert_eq!(
            read(&["wait-window", "--pid", "42", "--app-id", "foot"]),
            ask(
                false,
                Verb::WaitWindow {
                    app_id: Some("foot".to_owned()),
                    pid: Some(42),
                    timeout: None,
                }
            )
        );
    }

    /// `--timeout`, read or refused: a time that rounds to no nanosecond is refused, a usage
    /// error, rather than a wait that ends before it begins; one past what the clock can count is
    /// read, and has no deadline (`deadline_after`), rather than one that overflows.
    #[test]
    fn a_timeout_is_read_to_the_nanosecond_or_refused() {
        let timeout =
            |seconds: &str| match read(&["wait-window", "--pid", "1", "--timeout", seconds]) {
                Ok(Ask {
                    verb: Verb::WaitWindow { timeout, .. },
                    ..
                }) => Ok(timeout.expect("a timeout given")),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error),
            };
        for (seconds, read) in [
            ("2.5", Some(Duration::from_millis(2500))),
            ("1e-9", Some(Duration::from_nanos(1))),
            ("6e-10", Some(Duration::from_nanos(1))),
            (
                "1e19",
                Some(Duration::from_secs(10_000_000_000_000_000_000)),
            ),
            ("1e-10", None),
            ("4e-10", None),
            ("0", None),
            ("-0", None),
            ("-1", None),
            ("NaN", None),
            ("inf", None),
            ("1e20", None),
            ("1e300", None),
            ("", None),
            ("1s", None),
        ] {
            assert_eq!(timeout(seconds).ok(), read, "{seconds:?}");
        }
        let now = Instant::now();
        assert_eq!(deadline_after(now, None), None);
        assert_eq!(
            deadline_after(now, Some(Duration::from_secs(2))),
            Some(now + Duration::from_secs(2))
        );
        assert_eq!(
            deadline_after(now, Some(Duration::from_secs(10_000_000_000_000_000_000))),
            None,
            "past what an Instant holds: no deadline, no overflow"
        );
        assert_eq!(deadline_after(now, Some(Duration::MAX)), None);
    }

    /// A connection to a peer of the test's own, whose other end is returned.
    fn connection_pair() -> (Connection, UnixStream) {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let connection = Connection {
            reader: BufReader::new(ours.try_clone().expect("a copy")),
            writer: ours,
        };
        (connection, theirs)
    }

    /// A line comes whole, or cut over writes; a line past the deadline is timed out, and so is a
    /// line that trickles in a byte at a time, each sooner than the time left: the deadline
    /// bounds the whole line, not each read. Without a deadline the line is read however slowly
    /// it comes. A line already read whole is given past the deadline.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "a test's threads are not Yuna's tasks (ADR-0152)"
    )]
    fn the_deadline_bounds_a_whole_line_however_many_reads() {
        let (mut connection, mut theirs) = connection_pair();
        theirs.write_all(b"{\"a\"").expect("written");
        theirs.write_all(b":1}\n{\"b\":2}\n").expect("written");
        let soon = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(
            connection.next_line_by(soon),
            Ok(Some("{\"a\":1}".to_owned()))
        );
        let passed = Some(Instant::now());
        assert_eq!(
            connection.next_line_by(passed),
            Ok(Some("{\"b\":2}".to_owned())),
            "a line read whole already is given"
        );
        assert_eq!(connection.next_line_by(passed), Err(Unread::TimedOut));

        // A writer that sends a hundred bytes, one at a time, `pause` apart, then a newline.
        let trickle = |mut theirs: UnixStream, pause: Duration| {
            std::thread::spawn(move || {
                for _ in 0..100 {
                    if theirs.write_all(b"x").is_err() {
                        return;
                    }
                    std::thread::sleep(pause);
                }
                let _ = theirs.write_all(b"\n");
            })
        };
        // A second at least for the line, against a deadline of 200 ms: each byte comes long
        // before what is left of the deadline, so that a time given to each read anew would never
        // run out. A loaded machine only slows the writer.
        let (mut connection, theirs) = connection_pair();
        let writer = trickle(theirs, Duration::from_millis(10));
        let deadline = Instant::now() + Duration::from_millis(200);
        assert_eq!(
            connection.next_line_by(Some(deadline)),
            Err(Unread::TimedOut)
        );
        drop(connection);
        writer.join().expect("the writer");

        let (mut connection, theirs) = connection_pair();
        let writer = trickle(theirs, Duration::from_millis(1));
        assert_eq!(connection.next_line(), Ok(Some("x".repeat(100))));
        writer.join().expect("the writer");
        assert_eq!(connection.next_line(), Ok(None), "the writer closed");
    }

    /// A line past `MAX_REPLY` fails, one of `MAX_REPLY` bytes is read, and a line cut by its
    /// writer's end fails.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "a test's threads are not Yuna's tasks (ADR-0152)"
    )]
    fn a_line_is_max_reply_bytes_at_most_and_whole() {
        let send = |bytes: Vec<u8>| {
            let (mut connection, mut theirs) = connection_pair();
            let writer = std::thread::spawn(move || {
                let _ = theirs.write_all(&bytes);
            });
            let line = connection.next_line();
            drop(connection);
            writer.join().expect("the writer");
            line.map(|line| line.map(|line| line.len()))
        };
        let mut longest = vec![b'x'; MAX_REPLY];
        longest.push(b'\n');
        assert_eq!(send(longest), Ok(Some(MAX_REPLY)));
        let mut too_long = vec![b'x'; MAX_REPLY + 1];
        too_long.push(b'\n');
        assert!(
            matches!(send(too_long), Err(Unread::Failed(reason)) if reason.contains("at most")),
        );
        assert!(
            matches!(send(b"{\"cut\"".to_vec()), Err(Unread::Failed(reason)) if reason.contains("inside")),
        );
        assert_eq!(send(Vec::new()), Ok(None));
    }

    #[test]
    fn a_wrong_argument_is_a_usage_error() {
        for bad in [
            &[][..],
            &["--json"],
            &["--json", "--json", "version"],
            &["frobnicate"],
            &["version", "extra"],
            &["version", "--json"],
            &["windows", "--pid"],
            &["windows", "--pid", "0"],
            &["windows", "--pid", "-3"],
            &["windows", "--pid", "x"],
            &["windows", "--app-id"],
            &["windows", "--app-id", "a", "--app-id", "b"],
            &["windows", "--frob"],
            &["request"],
            &["request", ""],
            &["request", " "],
            &["request", "\r"],
            &["request", " \t\r "],
            &["request", "{}", "{}"],
            &["request", "{\"kind\":\"version\"}\n{\"kind\":\"version\"}"],
            &["wait-window"],
            &["wait-window", "--timeout", "1"],
            &["wait-window", "--app-id"],
            &["wait-window", "--app-id", "a", "--app-id", "b"],
            &["wait-window", "--pid", "0"],
            &["wait-window", "--pid", "x"],
            &["wait-window", "--app-id", "a", "--timeout", "0"],
            &["wait-window", "--app-id", "a", "--timeout", "-1"],
            &["wait-window", "--app-id", "a", "--timeout", "NaN"],
            &["wait-window", "--app-id", "a", "--timeout", "inf"],
            &["wait-window", "--app-id", "a", "--timeout", "1e300"],
            &[
                "wait-window",
                "--app-id",
                "a",
                "--timeout",
                "1",
                "--timeout",
                "2",
            ],
            &["wait-window", "--app-id", "a", "--frob"],
        ] {
            assert!(read(bad).is_err(), "{bad:?} was read");
        }
    }

    #[test]
    fn the_socket_is_yuna_socket_else_beside_the_wayland_display_else_none() {
        assert_eq!(
            socket_path(os("/run/x/yuna-3"), os("/run/user/1"), os("wayland-1")),
            Ok(PathBuf::from("/run/x/yuna-3"))
        );
        assert_eq!(
            socket_path(None, os("/run/user/1"), os("wayland-7")),
            Ok(PathBuf::from("/run/user/1/yuna-7"))
        );
        assert_eq!(
            socket_path(os(""), os("/run/user/1"), os("wayland-7")),
            Ok(PathBuf::from("/run/user/1/yuna-7"))
        );
        for (runtime, display) in [
            (os("/run/user/1"), None),
            (None, None),
            (None, os("wayland-1")),
            (os("relative"), os("wayland-1")),
            (os("/run/user/1"), os("/run/user/1/wayland-1")),
            (os("/run/user/1"), os("sway-1")),
            (os("/run/user/1"), os("")),
        ] {
            assert!(
                socket_path(None, runtime.clone(), display.clone()).is_err(),
                "{runtime:?} {display:?}"
            );
        }
    }

    #[test]
    fn a_stream_message_has_its_kind() {
        assert!(is_stream_message(r#"{"kind":"state","seq":3}"#));
        for other in [r#"{"ok":{}}"#, r#"{"kind":3}"#, "[]", "not json"] {
            assert!(!is_stream_message(other), "{other}");
        }
    }

    #[test]
    fn a_reply_is_ok_refused_error_or_unreadable() {
        assert_eq!(Reply::of(r#"{"ok":{"a":1}}"#), Reply::Ok(json!({"a": 1})));
        assert!(matches!(
            Reply::of(r#"{"refused":{"reason":"x"}}"#),
            Reply::Refused(_)
        ));
        assert!(matches!(
            Reply::of(r#"{"error":{"reason":"x"}}"#),
            Reply::Error(_)
        ));
        for unreadable in ["", "[]", "{}", r#"{"fine":1}"#, "not json"] {
            assert_eq!(Reply::of(unreadable), Reply::Unreadable, "{unreadable}");
        }
    }

    /// Pages are asked from each one's `next` until one has none, with the filters given; a
    /// page refused stops it, and so does a `next` that does not move forward.
    #[test]
    fn every_window_follows_next_to_the_last_page() {
        let pages = [
            json!({ "windows": [{ "id": 1 }, { "id": 2 }], "next": 2 }),
            json!({ "windows": [{ "id": 5 }], "next": 5 }),
            json!({ "windows": [], "next": null }),
        ];
        let mut asked = Vec::new();
        let windows = every_window(&Some("foot".to_owned()), Some(9), |request| {
            asked.push(request.clone());
            Ok(Reply::Ok(pages[asked.len() - 1].clone()))
        });
        assert_eq!(
            windows,
            Ok(vec![
                json!({ "id": 1 }),
                json!({ "id": 2 }),
                json!({ "id": 5 })
            ])
        );
        assert_eq!(
            asked,
            [
                json!({ "kind": "windows", "app_id": "foot", "pid": 9 }),
                json!({ "kind": "windows", "app_id": "foot", "pid": 9, "after": 2 }),
                json!({ "kind": "windows", "app_id": "foot", "pid": 9, "after": 5 }),
            ]
        );

        let stuck = every_window(&None, None, |_| {
            Ok(Reply::Ok(json!({ "windows": [], "next": 3 })))
        });
        assert!(matches!(stuck, Err(Paging::Broken(_))), "{stuck:?}");
        for page in [Reply::Unreadable, Reply::Ok(json!({ "next": null }))] {
            let unreadable = every_window(&None, None, |_| Ok(page.clone()));
            assert!(
                matches!(unreadable, Err(Paging::Unreadable(_))),
                "{page:?}: {unreadable:?}"
            );
        }
        let refused = Reply::Refused(json!({ "reason": "x" }));
        let stopped = every_window(&None, None, |_| Ok(refused.clone()));
        assert_eq!(stopped, Err(Paging::NotAnswered(refused)));
    }

    /// `wait-window` finds a window in the state or a page as soon as it is there; one that
    /// opens, by its `window_opened`; one whose application id becomes the one asked, by its
    /// `window_changed`, its process as it opened; never one closed, nor one of another process.
    #[test]
    fn wait_window_finds_a_window_in_the_state_or_once_it_opens() {
        let wanted = Wanted {
            app_id: Some("foot".to_owned()),
            pid: Some(42),
        };
        let mut watched = Watched::default();
        let state = json!({"kind": "state", "seq": 3, "windows": [
            {"id": 1, "app_id": "foot", "pid": 7},
            {"id": 2, "app_id": "other", "pid": 42},
        ], "next": null});
        assert_eq!(watched.read(&wanted, &state, "state"), None);
        let opened = json!({"kind": "window_opened", "window": 3, "app_id": null, "pid": 42});
        assert_eq!(watched.read(&wanted, &opened, "opened"), None);
        let changed = json!({"kind": "window_changed", "window": 1, "app_id": "foot"});
        assert_eq!(
            watched.read(&wanted, &changed, "changed"),
            None,
            "window 1 is another process's"
        );
        let closed = json!({"kind": "window_closed", "window": 3});
        assert_eq!(watched.read(&wanted, &closed, "closed"), None);
        let renamed = json!({"kind": "window_changed", "window": 3, "app_id": "foot"});
        assert_eq!(
            watched.read(&wanted, &renamed, "renamed"),
            None,
            "a window closed is forgotten"
        );
        let renamed = json!({"kind": "window_changed", "window": 2, "app_id": "foot"});
        assert_eq!(
            watched.read(&wanted, &renamed, "renamed"),
            Some(Found {
                id: 2,
                described: None,
                line: "renamed".to_owned()
            })
        );

        let page = json!({"kind": "windows", "windows": [
            {"id": 9, "app_id": "foot", "pid": 42},
        ], "next": null});
        let found = Watched::default().read(&wanted, &page, "page");
        assert_eq!(found.map(|found| found.id), Some(9));
        let by_pid = Wanted {
            app_id: None,
            pid: Some(42),
        };
        let opened = json!({"kind": "window_opened", "window": 5, "app_id": null, "pid": 42});
        let found = Watched::default().read(&by_pid, &opened, "opened");
        assert_eq!(
            found.map(|found| (found.id, found.described)),
            Some((5, None))
        );
    }

    #[test]
    fn each_message_of_a_subscription_is_one_line_of_text() {
        let state = json!({"kind": "state", "seq": 12, "outputs": [{"id": 1}],
            "workspaces": [{"output": 1, "workspaces": [{"id": 2}, {"id": 3}]}],
            "focused": 4, "windows": [{"id": 4}], "next": 4});
        assert_eq!(
            message_text(&state),
            "state at event 12: 1 outputs, 2 workspaces, 1 windows, window 4 focused, more \
             windows follow"
        );
        assert_eq!(
            message_text(&json!({"kind": "windows", "windows": [{"id": 5}], "next": null})),
            "1 windows more"
        );
        assert_eq!(
            message_text(&json!({"kind": "missed", "count": 37})),
            "missed 37 events: the state follows"
        );
        assert_eq!(
            message_text(&json!({"kind": "synced"})),
            "synced: the events follow"
        );
        assert_eq!(
            message_text(&json!({"seq": 13, "time_ns": 5, "kind": "window_opened",
                "window": 6, "app_id": "foot", "title": "two\nlines", "pid": null,
                "shell": "xdg"})),
            "window_opened 13: app_id \"foot\", pid null, shell \"xdg\", title \
             \"two\\nlines\", window 6"
        );
    }

    #[test]
    fn protocols_are_compared_both_ways() {
        assert!(protocols_compared(Some(0), 1).contains("older than yuna msg's"));
        assert!(protocols_compared(Some(2), 1).contains("newer than yuna msg's"));
        assert!(protocols_compared(Some(1), 1).contains("yuna msg's own"));
        assert!(protocols_compared(None, 1).contains("could not be read"));
    }

    #[test]
    fn text_gives_one_line_for_each_thing() {
        let window = json!({
            "id": 3, "app_id": "foot", "title": "two\nlines", "pid": 42, "output": 1,
            "workspace_id": 2, "workspace": null,
            "place": { "x": 16.0, "y": 16.0, "width": 640.0, "height": 480.0 },
            "focused": true, "floating": true, "fullscreen": false, "minimised": false,
            "unresponsive": false,
        });
        assert_eq!(
            window_text(&window),
            "window 3: \"foot\" \"two\\nlines\" pid 42, output 1, workspace 2 -, 640.0x480.0 at \
             16.0,16.0, focused, floating"
        );
        let outputs = json!({ "outputs": [{
            "id": 1, "name": "HEADLESS-1", "width": 3840, "height": 2160,
            "refresh_mhz": 240000, "scale": 1.5, "vrr": null, "hdr": null,
            "logical": { "x": 0.0, "y": 0.0, "width": 2560.0, "height": 1440.0 },
        }]});
        assert_eq!(
            outputs_text(&outputs),
            "output 1 HEADLESS-1: 3840x2160 at 240 Hz, scale 1.5, logical 2560.0x1440.0 at \
             0.0,0.0"
        );
        let workspaces = json!({ "outputs": [{ "output": 1, "workspaces": [
            { "id": 2, "name": "code", "shown": true, "windows": [3, 4] },
            { "id": 5, "name": null, "shown": false, "windows": [] },
        ]}]});
        assert_eq!(
            workspaces_text(&workspaces),
            "output 1, workspace 2 \"code\": 2 windows, shown\noutput 1, workspace 5 -: 0 windows"
        );
        assert_eq!(
            version_text(&json!({ "version": "0.1.0", "protocol": 1 })),
            "yuna 0.1.0, protocol 1"
        );
    }
}
