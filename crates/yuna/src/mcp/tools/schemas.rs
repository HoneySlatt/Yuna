//! Every tool's definition, as `tools/list` gives it: its name, its title, its description and
//! the schema of its arguments, always in the same order. The descriptions are what a model
//! learns the tools from.
//!
//! Its neighbours: `arguments.rs` reads the properties each schema names, and the tests check
//! that it reads every one (the tests in `mod.rs`); the bounds the descriptions state are `mod.rs`'s,
//! and the dispatch's (`crate::command`) for those on what an agent's seat asks.

use serde_json::{Value, json};

use super::{
    DEFAULT_CLIPBOARD_BYTES, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_TEXT_BYTES, MAX_FRAMES_PER_REPLY,
    MAX_LOG_READ, MAX_RECORDS_PER_REPLY, MAX_WAIT, MAX_WINDOWS_PER_PAGE, TEXT_TYPES,
};
use crate::command::{MAX_OUTPUT_PIXELS, MAX_OUTPUT_SIDE, MAX_WORKSPACE_NAME};
use crate::ipc::MAX_LINE;
use crate::mcp::accessibility::MAX_NODES;
use crate::mcp::events::Kind;
use crate::mcp::{MAX_CLOSING_PIDS, MAX_SEATS};
use crate::rest::{Cause, Source};
use crate::{CLIPBOARD_TIMEOUT, KEPT_COMMITS, KEPT_FRAMES, KEPT_INPUTS, MAX_LAYOUT_NAME};

/// What a seat's id means in a schema: every tool acts on one seat, which `clock` and `rest` may
/// leave out while one alone is live.
const SEAT_PROPERTY: &str = "the seat's handle, from `seat create`";

/// Every tool's definition, for `tools/list`, always in this order. A tool that only reads says so
/// in `readOnlyHint`: without it, Claude Code and Codex send a server's calls one at a time
/// (ADR-0222). `capture` does not have it yet: a second capture of a seat is refused while the
/// first is in flight, rather than wait its turn.
pub fn definitions() -> Value {
    let seat = json!({ "type": "integer", "minimum": 2, "description": SEAT_PROPERTY });
    let kind_names: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
    let source_names: Vec<&str> = Source::ALL.iter().map(|source| source.name()).collect();
    let cause_names: Vec<&str> = Cause::ALL.iter().map(|cause| cause.name()).collect();
    // `seat create`'s output and `outputs create`'s take the same two (ADR-0049); `outputs
    // configure` takes them too, the output's own by default, and 0 for no VRR range.
    let vrr_min_create = "create: run under VRR, from this many refreshes a second up to rate, \
        which must be at least twice it; by default a fixed rate, or the server's default \
        output's range when rate is left out too";
    let hdr_create = "create: true announces the HDR colours of the owner's monitor, a \
        PG32UCDM; false, SDR; by default as the server's default output";
    let vrr_min = |minimum: u32, more: &str| {
        json!({ "type": "number", "minimum": minimum, "maximum": 500,
            "description": format!("{vrr_min_create}{more}") })
    };
    let hdr =
        |more: &str| json!({ "type": "boolean", "description": format!("{hdr_create}{more}") });
    let own = "; configure: the output's own by default";
    json!([
        {
            "name": "seat",
            "title": "Seats",
            "description": format!("Create a seat of your own, list the seats, or close one. A seat \
                has its own pointer, keyboard, focus and clipboard, its own outputs and workspaces, \
                and its own Wayland socket, which the programs it starts use; no input, focus \
                or clipboard of one seat reaches another. Create one first: every other tool takes \
                its handle, which clock and rest may leave out while one seat alone is live. Each \
                seat is served by a Yuna process of its own, whose pid create and list give; should \
                it end, its calls fail with the cause, its handle stays dead, and the other seats go \
                on: create another. list gives answering: false for one that is stuck, which close \
                ends all the same. {MAX_SEATS} seats are live at most. Closing it releases what it \
                holds, disconnects its windows, ends its programs and every process they started \
                (SIGTERM and SIGCONT, then SIGKILL 2 s later) and removes its outputs; it answers \
                once they are gone, in 3 s, with the pids it ended and those left running, \
                {MAX_CLOSING_PIDS} of each at most, and ended_count and left_running_count, their \
                whole counts. A stuck seat's Yuna is killed after 5 s, its programs with it, and \
                those lists then name that Yuna alone. \
                A seat, as create and list give it, names its containment from its first \
                program on, while its programs' init runs: namespace or tree, as spawn's \
                programs say; null before."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "close"] },
                    "width": { "type": "integer", "minimum": 1, "maximum": MAX_OUTPUT_SIDE,
                        "description": "create: its output's physical pixels; default 3840" },
                    "height": { "type": "integer", "minimum": 1, "maximum": MAX_OUTPUT_SIDE,
                        "description": "create: physical pixels; default 2160" },
                    "rate": { "type": "number", "minimum": 1, "maximum": 1000,
                        "description": "create: refreshes a second; default 240" },
                    "scale": { "type": "number", "minimum": 0.25, "maximum": 8,
                        "description": "create: physical pixels per logical unit, taken at its nearest \
                            120th; default 1.5" },
                    "vrr_min": vrr_min(1, ""),
                    "hdr": hdr(""),
                    "seat": { "type": "integer", "minimum": 2, "description": "close: its handle" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "outputs",
            "title": "Virtual outputs",
            "description": format!("List, create, configure or remove a seat's virtual outputs: \
                screens no monitor shows, drawn at their own size, rate and scale, at a fixed \
                rate or under VRR, announcing SDR or HDR colours. Windows open on the seat's \
                focused output. Coordinates are logical: physical pixels divided by the scale. \
                A seat keeps one output at least. An output's side is {MAX_OUTPUT_SIDE} pixels \
                at most, and a seat's outputs hold {MAX_OUTPUT_PIXELS} pixels at \
                most together, those of 16 at 3840 × 2160. list gives each output's VRR range \
                in Hz and the \
                monitor whose HDR colours it announces, each null when it has none. configure \
                changes an output as a monitor set to another mode, whole or not at all: it \
                keeps its top-left corner, the seat's outputs on its right move with its right \
                edge so that none overlaps it, and its windows are placed again in it; X11 \
                windows keep the scale their X server started with. create and configure \
                answer with the output as list gives it."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string",
                        "enum": ["list", "create", "configure", "remove"] },
                    "seat": seat,
                    "width": { "type": "integer", "minimum": 1, "maximum": MAX_OUTPUT_SIDE,
                        "description": format!("create: physical pixels; default 3840{own}") },
                    "height": { "type": "integer", "minimum": 1, "maximum": MAX_OUTPUT_SIDE,
                        "description": format!("create: physical pixels; default 2160{own}") },
                    "rate": { "type": "number", "minimum": 1, "maximum": 1000,
                        "description": format!("create: refreshes a second; default 240{own}") },
                    "scale": { "type": "number", "minimum": 0.25, "maximum": 8,
                        "description": format!(
                            "create: physical pixels per logical unit, taken at its nearest 120th; \
                            default 1.5{own}") },
                    "vrr_min": vrr_min(0, &format!(
                        "{own}, kept when rate changes; 0 runs it at a fixed rate"
                    )),
                    "hdr": hdr(own),
                    "output": { "type": "integer",
                        "description": "remove, configure: the output's id" }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "workspaces",
            "title": "Workspaces",
            "description": "List a seat's workspaces by output, with their ids and windows; \
                create or remove a named one; show one; or move a window to one, created if \
                needed. A removed workspace keeps its windows and its id, unnamed: a workspace \
                keeps its id for its life, as windows' and events' workspace_id give it. Every \
                action answers with the seat's workspaces by output, which stop before the \
                workspace that would take the reply past 1 MiB, the outputs after it listing \
                none, left_out_workspaces then counting those left out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string",
                        "enum": ["list", "create", "remove", "focus", "move_window"] },
                    "seat": seat,
                    "name": { "type": "string", "minLength": 1, "maxLength": MAX_WORKSPACE_NAME,
                        "description": format!("create, remove, focus: the workspace's name, \
                            {MAX_WORKSPACE_NAME} bytes at most in UTF-8") },
                    "output": { "type": "integer",
                        "description": "create: the output it lives on; the focused one by default" },
                    "window": { "type": "integer", "description": "move_window: the window's id" },
                    "workspace": { "type": "string", "minLength": 1,
                        "maxLength": MAX_WORKSPACE_NAME,
                        "description": format!("move_window: the workspace's name, \
                            {MAX_WORKSPACE_NAME} bytes at most in UTF-8") }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "spawn",
            "title": "Programs",
            "description": "Start a program on a seat, list a seat's programs, stop one, read \
                its log, or make it stuck or slow. A program gets its seat's Wayland socket and \
                X display, an environment without Yuna's own DISPLAY or the user's D-Bus, and a \
                log of its output and errors; its windows open on its seat. It runs on its \
                seat's throwaway home, never the user's: HOME names a folder the seat's \
                programs share, removed when the seat closes, with XDG_CONFIG_HOME, \
                XDG_DATA_HOME, XDG_CACHE_HOME and XDG_STATE_HOME inside it; a variable named in \
                env wins, to give a program a test profile, or the user's own home on purpose. env \
                {\"WAYLAND_DEBUG\": \"client\"} writes its Wayland trace to its log. A \
                program's tree is every process it started, those that left its process group \
                or its session included: it ends with its seat, and with Yuna however Yuna ends. \
                containment says how its seat holds it: namespace, in the seat's own user, PID \
                and mount namespaces, which its seat's programs share, with a /proc of their own, \
                so that a pid a program prints is its namespace's while pid here is the one Yuna \
                and the agent's shell see, and a setuid program such as sudo does not elevate; \
                tree, where the kernel refuses namespaces (Ubuntu's AppArmor, a container), the \
                same tree on the machine's own pids, where a setuid program elevates, a \
                program's kill -9 -1 reaches every process of the user's, the user's session \
                included, and the seat's init, should it be killed at the same moment as Yuna, \
                leaves its programs running. A seat's init that does not answer within 5 s ends every program of the \
                seat. list gives each program's state, \
                group_running, whether any process of its tree still runs, its log's size, its \
                run_percent (100 free, 0 frozen) and protocol_error: the last Wayland protocol \
                error one of its connections was ended for (interface, object, code, message), \
                null for none. pid is null for a program that ended before Yuna read it, \
                exit_code and signal both null when its end is unknown. A program's command \
                gives its arguments while they take 4 KiB, a NUL counted after each, the last \
                one given cut, and command_bytes their whole length in bytes. stop sends its whole \
                tree SIGTERM then SIGCONT, or SIGKILL with force. log gives text, the \
                bytes from to to of its output as UTF-8, invalid bytes replaced: max_bytes of \
                them, 64 KiB by default, 1 MiB at most, from the byte offset from since it \
                started, or its newest without from. Where the reply would pass 1 MiB, a \
                control character taking up to 7 bytes there, the text stops earlier, at a \
                character's edge: read on from to; without from, it starts later instead, \
                still ending at the newest byte. size is every byte it wrote, dropped \
                those its log did not keep: a log keeps its first 256 KiB and its newest 1 MiB, and \
                once the seat's logs hold 32 MiB together, a new program's 64 KiB of each, the \
                oldest programs ended with a longer log forgotten first; \
                ended is true once its output has closed. freeze stops its whole tree \
                (SIGSTOP), answered once every process is stopped, until thaw continues it \
                (SIGCONT); slow lets it run run_percent of each 100 ms and stops it the rest, on \
                real time whatever the clock, until thaw, freeze, stop or the end of its tree. A \
                frozen program reads no event: once its \
                Wayland socket's buffer fills, Yuna closes its connection, and events tells \
                client_left with reason closed. Logs go when the seat closes. \
                With accessibility, it joins its seat's accessibility bus, which the first such \
                program starts, and the accessibility tool reads its tree: GTK, Qt, AccessKit \
                (egui) and the ATK bridge's toolkits turn their accessibility on, and Yuna \
                turns Chromium's pages on once it joins the bus. It also gets its seat's own session bus, DBUS_SESSION_BUS_ADDRESS, \
                unless env gives one: a GApplication is then unique on its seat, a second \
                instance handing over to the first and exiting. Without accessibility, a program \
                runs with its toolkit's accessibility off and has no session bus.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string",
                        "enum": ["start", "list", "stop", "log", "freeze", "thaw", "slow"] },
                    "seat": seat,
                    "command": { "type": "array", "items": { "type": "string" }, "minItems": 1,
                        "description": "start: the program, found in PATH, and its arguments" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" },
                        "description": "start: variables added to its environment" },
                    "cwd": { "type": "string", "description": "start: its working folder" },
                    "accessibility": { "type": "boolean",
                        "description": "start: on its seat's accessibility bus, its tree read \
                            by the accessibility tool, with its seat's session bus; false by \
                            default" },
                    "program": { "type": "integer",
                        "description": "stop, log, freeze, thaw, slow: the program's id" },
                    "force": { "type": "boolean",
                        "description": "stop: SIGKILL rather than SIGTERM" },
                    "from": { "type": "integer", "minimum": 0,
                        "description": "log: the first byte, an offset since it started; its \
                            newest bytes by default" },
                    "max_bytes": { "type": "integer", "minimum": 1, "maximum": MAX_LOG_READ,
                        "description": "log: how many bytes at most; 65536 by default" },
                    "run_percent": { "type": "integer", "minimum": 1, "maximum": 99,
                        "description": "slow: the share of each 100 ms it runs" }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "windows",
            "title": "Windows",
            "annotations": { "readOnlyHint": true },
            "description": "List a seat's windows, in the order they opened: id, seat, shell \
                (xdg for a Wayland program's window, x11 for an X11 program's), application id \
                (an X11 window's WM_CLASS class; null when its client gave none), title, process \
                id, output, workspace_id: its workspace's, which it keeps for its life, named or \
                not, \
                workspace (null for an unnamed one), rect: the logical rectangle it is drawn at \
                now, or where its output's last frame drew it when that frame was sampled \
                later (null when its output's frame does not draw it), place: its rectangle in the layout, where it rests \
                once its motion ends (null when hidden), motion_ends_ns: when its output's \
                motion ends, on the clock's scale (null at rest), focus, floating, fullscreen, \
                minimised: out of the layout, drawn nowhere and sent nothing until focused \
                again, its output and place null, floating and fullscreen those it comes back \
                with, \
                unresponsive: an X11 window asked to close that left its ping unanswered 5 s. \
                A title, an app_id or a workspace is cut to 512 bytes, as events cut them. \
                With neither --animations nor --reduced-motion, rect is place and \
                motion_ends_ns null. With colour, each window also gives colours: one \
                entry for each of its surfaces that declared its colours through \
                color-management-v1, its own, then its subsurfaces' and its popups': the \
                surface's role, transfer function, primaries (a protocol name, else their \
                chromaticities), luminances in cd/m², target primaries and luminance, \
                max_cll, max_fall and rendering intent. With after, a window's id, or limit, \
                gives a page: the windows whose id is above after, in that order, limit at \
                most (128, its default and its most), and next, the last window given while more \
                match after it: give it as after for the next page; null on the last page, \
                where there is none (an after of null is no after). A window opened meanwhile \
                comes on a later page; one closed meanwhile is not listed. Without either, \
                every window, next given only when the reply stops: past a few hundred windows, \
                more than an agent's tool output takes. A reply, paged or not, stops before the \
                window that would take it past 1 MiB, some ten times Claude Code's 25,000 tokens \
                of tool output, and gives next then. With wait_ms, waits up to that long for a \
                window that matches the filters, after included, when none does yet, and for one \
                that matches to be placed by the layout.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": seat,
                    "app_id": { "type": "string", "description": "only this application id: one of \
                        512 bytes at most finds the windows whose id, cut to 512 bytes as windows \
                        gives it, is it; a longer one is compared whole" },
                    "pid": { "type": "integer", "description": "only this client process" },
                    "colour": { "type": "boolean",
                        "description": "also give the colours each window's surfaces declared; \
                            false by default" },
                    "after": { "type": "integer", "minimum": 0,
                        "description": "the page's cursor: a window's id, or a reply's next; \
                            only the windows above it" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_WINDOWS_PER_PAGE,
                        "description": "how many windows the page lists at most; 128 by \
                            default once after is given" },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": MAX_WAIT.as_millis(),
                        "description": "how long to wait for a match; 0 by default" }
                },
                "required": ["seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "events",
            "title": "Events",
            "annotations": { "readOnlyHint": true },
            "description": "Wait for what happens on a seat, or read what happened since a \
                cursor, rather than asking in a loop. Each event gives seq, a number that grows \
                with each event of its seat and is never reused while the seat lives, so keep \
                one cursor for each seat; time_ns on the clock's scale; kind; and its fields; a \
                title, an app_id or a workspace is cut to 512 bytes. Yuna builds the events of \
                what changed at the end of each round, and at each events call, so that one \
                without after waits only for what comes after it; a window is told at most once \
                a build for each kind, and a window that opens and closes between two builds, \
                between two calls too, is told opened, then closed. Folded, the events give \
                what windows gives of each window but its rect, motion_ends_ns and colours, \
                which windows alone gives: one told opened is tiled, not fullscreen, \
                not minimised and answering until told otherwise, in the same build when it \
                opens so; and what workspaces gives of each workspace, its windows from \
                window_placed, but the order of the lists. Kinds: window_opened \
                (window, app_id, title, pid, shell); window_closed (window); window_changed \
                (window, title, app_id: either changed, however often since the last build); \
                window_placed (window, output, workspace_id, workspace, place: where it rests in \
                the layout changed, told once the layout is arranged); window_state_changed \
                (window, floating, fullscreen, minimised: any changed, all three as they are \
                now, as windows gives them); window_unresponsive (window: it \
                left a ping unanswered, as windows' unresponsive tells); window_responsive \
                (window: one told unresponsive answered a ping again); focus (window: the \
                seat's focus \
                moved, null for none); program_exited (program, exit_code or signal, the other \
                null, both null when its end is unknown); client_left (pid, program, reason, error: a Wayland connection of the \
                seat ended; reason protocol_error, with error's interface, object, code and \
                message, or closed, error null: it left, sent what is not Wayland, or could not \
                take its events; pid as windows gives it; program null for a client of no \
                program, or one whose process had exited before Yuna accepted it); \
                client_refused (bound, refused: the seat's socket closed connections at once, \
                the seat serving bound clients already, its Xwayland apart; refused counts them \
                since the seat's last client_refused; told at the first refusal, then at the \
                first a second or more after the last told: the refusals after the last told \
                wait for such a refusal, and are not told if none comes); \
                output_added and output_changed (output, description: the output as outputs \
                gives it when the event was recorded, null if it was gone); output_removed \
                (output); workspace_added and workspace_changed (workspace_id, name, output, \
                shown: a workspace came to an output of the seat, or any of the three changed, \
                all as they are now, told once a build; a special workspace, which workspaces \
                does not list, is never told); workspace_removed (workspace_id). With after, a \
                seq of the seat's or a \
                reply's next, gives the events after it, only kinds when given, at most 256 a \
                reply, stopping before the event that would take the reply past 1 MiB; an after \
                past the seat's newest event is refused. next is the cursor to give next, the \
                last event given when more wait, else the seat's newest, and missed how many \
                events of the seat after the cursor its log, which keeps its last 1024, \
                dropped: read windows, a page at a time, and workspaces again then. Without after, no past event: the reply's \
                next reads what comes. With wait_ms, waits up to that long, on real time \
                whatever the clock, for a first event that matches, and answers once the round \
                that recorded it ends, or at once when the log dropped events after the \
                cursor; timed_out is true when none came. Yuna keeps nothing between calls: \
                the cursor is yours.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": seat,
                    "after": { "type": "integer", "minimum": 0,
                        "description": "the cursor: an event's seq or a reply's next, of this \
                            seat; none for what comes from now" },
                    "kinds": { "type": "array", "minItems": 1,
                        "items": { "type": "string", "enum": kind_names },
                        "description": "only these kinds; every kind by default" },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": MAX_WAIT.as_millis(),
                        "description": "how long to wait for a first event; 0 by default" }
                },
                "required": ["seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "frames",
            "title": "Frames",
            "annotations": { "readOnlyHint": true },
            "description": format!("Read an output's frames: what made each, the input and the \
                commits it followed, and when it was shown. A frame is one refresh of the \
                output. Each gives seq, its number among the output's frames, the cursor; id, \
                an opaque number that names it, kept when its refresh is aimed again; outcome: \
                drawn, unchanged (nothing was damaged: the frame before shows on, and the \
                commits it covers are presented with it) or failed (the commits were \
                discarded); causes, among: {}; armed_ns, when its refresh was first armed, \
                ran_ns, when it ran, its deadline as last aimed, sampled_ns, the time its frame \
                shows the motion at, drawn_ns, when its drawing ended (null when not drawn), on \
                the clock's scale; boundary, the refresh it aimed at (seq, time_ns); \
                presented, the refresh it showed from (null when it failed), later than \
                boundary when late; late; inputs and commits, the numbers of the seat's inputs \
                and commits it covers, from first to before end: those since the output's \
                frame before. That is an order, not a cause: which input made which commit is \
                not known. The reply's inputs give each input those frames cover: seq, time_ns, \
                kind (motion, button, scroll, key, modifiers, text), device, an object: kind \
                seat, the seat's own keyboard and pointer, or virtual, with program, the \
                program of the client whose virtual device sent it (null for none); and call, the pointer or keyboard call that \
                sent it, as its reply numbers it (null for none); commits, each commit: seq, \
                time_ns (when Yuna applied it, once its buffer was drawn), program (null for none, or a client that left), window (null for \
                none), surface (its id in its client's protocol) and content (whether it \
                brought a buffer, never damage alone). With after, a frame's seq or a reply's \
                next, gives the frames after it, at most {MAX_FRAMES_PER_REPLY} a reply, and \
                fewer when their inputs or commits would pass {MAX_RECORDS_PER_REPLY}: a first \
                frame past that gives its latest, counted in left_out_inputs and \
                left_out_commits. next is the cursor to give next, the output's newest frame \
                when no more wait. The seat keeps its last {KEPT_FRAMES} frames, its outputs' \
                together, {KEPT_INPUTS} inputs and {KEPT_COMMITS} commits: missed counts the \
                output's frames after the cursor it dropped, missed_inputs and missed_commits \
                what the frames given cover that it dropped. Without after, no past frame: the \
                reply's next reads what comes; after 0 reads every frame kept. It never waits: \
                a frame comes at its output's refresh, on a manual clock once clock advance \
                passes it; an after past the newest frame is refused.", cause_names.join(", ")),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": seat,
                    "output": { "type": "integer", "minimum": 1,
                        "description": "one of the seat's outputs, as outputs lists them" },
                    "after": { "type": "integer", "minimum": 0,
                        "description": "the cursor: a frame's seq or a reply's next, of this \
                            output; none for what comes from now" }
                },
                "required": ["seat", "output"],
                "additionalProperties": false
            }
        },
        {
            "name": "accessibility",
            "title": "Accessibility tree",
            "annotations": { "readOnlyHint": true },
            "description": "Find nodes of the accessibility trees of a seat's programs started \
                with spawn start and accessibility: true, a button by its name for one: each \
                node's window, app (its process id), role and name as AT-SPI gives them, \
                description, states, and rect, its rectangle in its output's logical units from \
                the output's top-left corner, the units pointer takes: click its centre to press \
                it. rect is null when Yuna cannot place the node right, and no_rect then says \
                why (no window, its window not drawn, its toolkit's units unknown): use the \
                keyboard then. Chromium's pages are read with accessibility: true alone, from \
                about a second after the program starts; until then, its note in apps says so. \
                name is a part of the node's name, \
                compared without regard to case; role an AT-SPI role name (button, check box, \
                text, frame, label…); states AT-SPI state names the node must all have \
                (focused, checked, sensitive, showing…). window or pid limit the walk to that \
                program's tree. A walk visits max_nodes nodes at most, 10000 by default, and \
                gives 256 nodes at most, more true past them; each program has 3 s to answer, \
                and one that does not is told so in apps, never holding the others; while it \
                still owes those replies and sends nothing, later calls do not ask it again and \
                tell it not answering. A reply gives apps first, then nodes, and stops before \
                the program or the node that would take it past 1 MiB, more true then, and \
                left_out_apps the programs left out of apps, when some are. With wait_ms, waits \
                up to that long for a node that matches and has a rect, or whose no_rect no \
                later walk changes (an application's root, a node without an area or whose \
                extents its toolkit refused, its window minimised or hidden), walking again as \
                the programs change; then it gives the \
                last whole walk's nodes, timed_out true. A program started without \
                accessibility is not on the bus.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": seat,
                    "window": { "type": "integer", "description": "only this window's program" },
                    "pid": { "type": "integer", "description": "only this process's tree" },
                    "name": { "type": "string", "minLength": 1,
                        "description": "a part of the name, any case" },
                    "role": { "type": "string", "description": "an AT-SPI role name" },
                    "states": { "type": "array", "items": { "type": "string" },
                        "description": "AT-SPI state names the node must all have" },
                    "max_nodes": { "type": "integer", "minimum": 1, "maximum": MAX_NODES,
                        "description": "the most nodes visited; 10000 by default" },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": MAX_WAIT.as_millis(),
                        "description": "how long to wait for a match placed, or never placeable; 0 by default" }
                },
                "required": ["seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "capture",
            "title": "Capture",
            "description": "Capture what one of a seat's outputs shows, as a PNG image of its \
                newest frame: the one being drawn when a change is on its way, else the last \
                one drawn. All of the output, its first by default, a region of it, or a \
                window: what the output shows where the window is, what covers it included; \
                a hidden window is refused. By default at the logical size, where a pixel is \
                a logical unit, the units pointer takes; size physical gives every physical \
                pixel. The result tells how the image maps to its output, logical = x + pixel \
                × units_per_pixel, and gives a capture id: pointer takes it, with x and y in \
                that image's pixels. One capture of a seat at a time, and in all one more than \
                the machine encodes at once: past them, or while every encoder runs, a capture \
                is refused until one is answered. It comes once the clock reaches the boundary \
                its frame is presented at: on a manual clock, advance it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": seat,
                    "output": { "type": "integer",
                        "description": "the output; the seat's first by default" },
                    "window": { "type": "integer",
                        "description": "a window's id, instead of an output or a region" },
                    "region": {
                        "type": "object",
                        "description": "a rectangle of the output, in whole logical units from \
                            its top-left corner",
                        "properties": {
                            "x": { "type": "integer", "minimum": 0 },
                            "y": { "type": "integer", "minimum": 0 },
                            "width": { "type": "integer", "minimum": 1 },
                            "height": { "type": "integer", "minimum": 1 }
                        },
                        "required": ["x", "y", "width", "height"],
                        "additionalProperties": false
                    },
                    "size": { "type": "string", "enum": ["logical", "physical"],
                        "description": "logical by default" }
                },
                "required": ["seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "pointer",
            "title": "Pointer",
            "description": "Move, press, release, click or scroll a seat's pointer, or read \
                where it is. x and y are logical units from the top-left corner of one of the \
                seat's outputs, its first by default, which are a whole output's capture's \
                pixels at the logical size; with capture, they are pixels of that capture's \
                image, which Yuna maps to its output. press, release, click and scroll move \
                first when x and y are given. A press focuses the window under it. Drag in \
                several calls: press, move, release. The result tells where the pointer is, \
                in the output's logical units whatever x and y were given in, the window under \
                it and the position on its surface, and the cursor its client last asked for, \
                before it handled this call's input; and call, this call's number, which the \
                inputs it sent give in frames.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string",
                        "enum": ["get", "move", "press", "release", "click", "scroll"] },
                    "seat": seat,
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "output": { "type": "integer", "description": "the output x and y are on" },
                    "capture": { "type": "integer",
                        "description": "a capture's id, among the seat's last 16: x and y are \
                            pixels of its image, instead of an output's units" },
                    "button": { "type": "string",
                        "enum": ["left", "right", "middle", "back", "forward"],
                        "description": "press, release, click: left by default" },
                    "dx": { "type": "number", "description": "scroll: wheel steps, right positive" },
                    "dy": { "type": "number", "description": "scroll: wheel steps, down positive" }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "keyboard",
            "title": "Keyboard",
            "description": "Press, release or tap keys on a seat's keyboard, type text, show \
                text being composed, or change its layout, to the window its keyboard is on, or \
                read where it is. Keys are named as XKB names them: Return, a, F5, BackSpace, \
                Left; a name presses a key that types that keysym, alone where one does, and \
                adds no modifier. tap takes keys joined by +, the last pressed while the others \
                are held: ctrl+shift+t; ctrl, shift, alt, super and altgr name modifiers. type \
                types text through the seat's layout, us unless changed, with Shift, AltGr and \
                the layout's own switch between its layouts, any character included: one its \
                keys do not type is committed to the text field there when it speaks \
                text-input-v3. preedit shows text being composed in that text field, as an input \
                method does, until the next type replaces it; empty text clears it. layout sets \
                the seat's XKB layout, variant and options, on the evdev rules and a pc105 \
                keyboard: fr, or us,ru with the option grp:alt_shift_toggle; every program of \
                the seat gets the new keymap; it is refused while a key is held, and for a \
                layout, variant or option XKB's rules do not know. The result tells the window \
                the keyboard is on and whether a text field is enabled there; get's and \
                layout's tell the seat's layout, variant and options too; and call, this call's \
                number, which the inputs it sent give in frames. A click focuses a window; the \
                keyboard follows it at the output's next refresh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string",
                        "enum": ["get", "press", "release", "tap", "type", "preedit", "layout"] },
                    "seat": seat,
                    "key": { "type": "string", "minLength": 1,
                        "description": "press, release: the key's name" },
                    "keys": { "type": "string", "minLength": 1,
                        "description": "tap: keys joined by +" },
                    "text": { "type": "string",
                        "description": "type: the text; preedit: the text being composed" },
                    "layout": { "type": "string", "minLength": 1, "maxLength": MAX_LAYOUT_NAME,
                        "description": format!("layout: XKB's layouts, joined by commas, four \
                            at most: fr, us,ru; {MAX_LAYOUT_NAME} bytes at most in UTF-8") },
                    "variant": { "type": "string", "maxLength": MAX_LAYOUT_NAME,
                        "description": format!("layout: their variants, one for each layout, \
                            joined by commas; each layout's default when left out; \
                            {MAX_LAYOUT_NAME} bytes at most in UTF-8") },
                    "options": { "type": "string", "maxLength": MAX_LAYOUT_NAME,
                        "description": format!("layout: XKB's options, joined by commas, such \
                            as grp:alt_shift_toggle; none when left out; {MAX_LAYOUT_NAME} bytes \
                            at most in UTF-8") }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "clipboard",
            "title": "Clipboard",
            "description": format!("Read, set or clear a seat's clipboard, or its primary \
                selection, which its X11 and Wayland programs copy to and paste from alike. get \
                gives the MIME types the selection offers, none when it is empty, and the data of \
                one of them, mime, by default the first text type it offers of {text_types}, \
                null when it offers none: as text when it is UTF-8 with no control character \
                but tab, newline and carriage return, else in base64 with base64 true; at \
                most max_bytes, with truncated when there was more. It waits for the \
                program that copied to write the data, {timeout} s at most, then answers with \
                what came and timed_out. set holds the selection for you, offering text as \
                {agent_types}, until a program copies something else or clear; a program pastes \
                it while its window has the seat's keyboard, as any paste. clear empties the \
                selection, whoever copied it.",
                text_types = TEXT_TYPES.join(", "),
                timeout = CLIPBOARD_TIMEOUT.as_secs(),
                agent_types = crate::selection::AGENT_MIME_TYPES.join(", ")),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["get", "set", "clear"] },
                    "seat": seat,
                    "selection": { "type": "string", "enum": ["clipboard", "primary"],
                        "description": "clipboard by default; primary is the selection a middle \
                            click pastes" },
                    "mime": { "type": "string", "minLength": 1,
                        "description": "get: the MIME type to read, one the selection offers" },
                    "max_bytes": { "type": "integer", "minimum": 1,
                        "maximum": MAX_CLIPBOARD_BYTES,
                        "description": format!(
                            "get: the most bytes of data given; {DEFAULT_CLIPBOARD_BYTES} by \
                             default") },
                    "text": { "type": "string",
                        "description": format!(
                            "set: the text, {MAX_CLIPBOARD_TEXT_BYTES} bytes at most in UTF-8; \
                             the request's line, the text escaped as JSON included, is \
                             {MAX_LINE} bytes at most") }
                },
                "required": ["action", "seat"],
                "additionalProperties": false
            }
        },
        {
            "name": "clock",
            "title": "Clock",
            "description": "Read a seat's clock, on CLOCK_MONOTONIC's scale, in nanoseconds; or \
                advance it, when Yuna was started with --manual-clock, running every frame due \
                on the way. It never moves past real time. At rest, next_deadline_ns is null; \
                drawing is true while the GPU draws a frame, else absent. Each seat has its own.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["now", "advance"] },
                    "seat": { "type": "integer", "minimum": 2,
                        "description": "whose clock; the only live seat's by default" },
                    "by_ns": { "type": "integer", "minimum": 1,
                        "description": "advance: nanoseconds" },
                    "by_ms": { "type": "number", "exclusiveMinimum": 0,
                        "description": "advance: milliseconds, instead of by_ns" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "rest",
            "title": "Rest audit",
            "annotations": { "readOnlyHint": true },
            "description": format!("Name what woke Yuna and what made it draw: at rest, \
                nothing does. Without wait_ms, what was counted since Yuna started; with \
                wait_ms, what is counted in the next wait_ms of real time, whatever the clock, \
                answered at its end, this call's own timer left out, and the wake it caused \
                when nothing else woke Yuna with it; this call's request came before that \
                window and its reply goes after it. The timer of --rest-audit's log is never \
                counted, in a window or since Yuna started. It counts among the calls that wait, \
                and fails when its seat closes. since_ns and now_ns are the counts' start and \
                end on the clock's scale. wakes: the times the seat's Yuna woke. sources: \
                each source that woke it, with how many times: {}. clients: each client that \
                woke Yuna or made it draw, with pid, program (null for none), seat, xwayland \
                (its seat's Xwayland, the client of every X11 program there), wakes (times it \
                had something to send when the clients woke Yuna), commits and draws (frames \
                drawn with one of its commits among their causes: a commit that brought a \
                buffer, a window's first included, never one of damage or a frame callback \
                alone); clients_gone: the same \
                for the clients that left, together, with their count; \
                unnamed_client_wakes: the clients' wakes in which Yuna named none, out of \
                descriptors. x11_clients: each X11 program with a window whose X11 manager's \
                events woke Yuna, with pid (null without XRes), seat and wakes (rounds in which \
                the manager told Yuna of its windows), named while it has a window. programs: \
                each program whose output (output_wakes) or pace (pace_wakes) woke Yuna. \
                frames: the frames drawn; draw_causes: each cause with its frames, a frame \
                counted under each of its causes: {}. programs, clients and x11_clients stop, \
                in that order, before the entry that would take the reply past 1 MiB, \
                left_out_programs, left_out_clients and left_out_x11_clients then counting \
                those left out. With seat, only that seat's clients, \
                programs, sockets, outputs' refreshes, Xwayland, accessibility and session buses (counted \
                together as accessibility_*) and \
                clipboard reads and writes, beside Yuna's own parts: \
                the fences of the clients' drawing, the ends of the outputs' frames, signals, \
                a test seam's waker, MCP's input and output, encoders, waiting calls, \
                captures' timers, \
                the programs' throttle, the hidden windows' frames, X11 answers and drags' \
                time limits; wakes and \
                unnamed_client_wakes are the whole Yuna's, an unnamed wake's client being \
                unknown.",
                source_names.join(", "), cause_names.join(", ")),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seat": { "type": "integer", "minimum": 2,
                        "description": "whose Yuna, and only this seat's, beside Yuna's own parts; \
                            the only live seat's by default, with all its Yuna counted" },
                    "wait_ms": { "type": "integer", "minimum": 1, "maximum": MAX_WAIT.as_millis(),
                        "description": "count this long from now and answer then; by \
                            default, what was counted since Yuna started" }
                },
                "additionalProperties": false
            }
        }
    ])
}
