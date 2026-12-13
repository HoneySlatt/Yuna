//! `yuna msg`: asks a running Yuna through its IPC socket, and prints its answer
//! ([ADR-0183](../../../docs/adr/0183-the-ipcs-reads-and-commands-minimise-a-floating-size-outputs.md),
//! [ADR-0184](../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
//!
//! A verb for each read, `version`, `outputs`, `workspaces`, `focused` and `windows`, which pages
//! through every window; and `request`, which sends one request as written and prints its reply
//! as it came. Text for a person by default, one line for each output, workspace or window;
//! `--json` prints the reply as it came, and for `windows` one array of every page's windows.
//!
//! **The socket** is `YUNA_SOCKET`; else `yuna-N` in `XDG_RUNTIME_DIR` beside `WAYLAND_DISPLAY`'s
//! `wayland-N`; else none: it never guesses one, which could reach the owner's desktop.
//!
//! **Its exit status**: 0 when Yuna answered; 1 when it refused the request or could not read it,
//! when it served no more connections, or when the answer could not be written; 2 on a usage
//! error, a blank request among them, no socket, a connection that failed, or a reply it cannot
//! read. A reader that left early (`yuna msg windows | head -1`) ends it quietly, as if all was
//! written. When Yuna does not know a request (`unknown_command`), or its reply cannot be read, a
//! page of windows included, it asks Yuna's `version` and says whose protocol is the older
//! ([ADR-0181](../../../docs/adr/0181-the-ipcs-contract-in-0-x-examples-checked-both-ways-a-protocol-revision.md)).

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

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
}

/// Reads the arguments that follow `msg`; a usage error says what is wrong.
pub fn read_arguments(arguments: &[OsString]) -> Result<Ask, String> {
    let mut arguments = arguments.iter();
    let mut json = false;
    let verb = loop {
        let Some(argument) = arguments.next() else {
            return Err(
                "msg needs a verb: version, outputs, workspaces, focused, windows or request"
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

/// The verb's name, for a message.
fn name_of(verb: &Verb) -> &'static str {
    match verb {
        Verb::Version => "version",
        Verb::Outputs => "outputs",
        Verb::Workspaces => "workspaces",
        Verb::Focused => "focused",
        Verb::Windows { .. } => "windows",
        Verb::Request(_) => "request",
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
    /// No socket, a connection that failed, or a reply that cannot be read.
    Broken,
}

impl Outcome {
    fn exit_code(self) -> ExitCode {
        match self {
            Outcome::Answered => ExitCode::SUCCESS,
            Outcome::Failed => ExitCode::from(1),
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
        let mut reply = Vec::new();
        let read = (&mut self.reader)
            .take(MAX_REPLY as u64 + 1)
            .read_until(b'\n', &mut reply)
            .map_err(|error| format!("the reply could not be read: {error}"))?;
        if read == 0 {
            return Err("Yuna closed the connection without a reply".to_owned());
        }
        if reply.pop() != Some(b'\n') {
            return Err(if read > MAX_REPLY {
                format!("a reply is {MAX_REPLY} bytes at most")
            } else {
                "the connection ended inside a reply".to_owned()
            });
        }
        String::from_utf8(reply).map_err(|_| "the reply is not UTF-8".to_owned())
    }

    /// Sends `request` and reads its reply, as JSON.
    fn ask(&mut self, request: &Value) -> Result<(String, Reply), String> {
        let line = self.exchange(&request.to_string())?;
        let reply = Reply::of(&line);
        Ok((line, reply))
    }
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
            // `windows` pages in `windows`; a request's reply is printed as it came.
            Verb::Windows { .. } | Verb::Request(_) => String::new(),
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
