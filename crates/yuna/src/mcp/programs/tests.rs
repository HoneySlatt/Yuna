//! The tests of the programs' environment, logs and folders.

use std::ffi::OsStr;

use super::folder::{HOMES_FOLDER, PROGRAMS_FOLDER};
use super::homes::{add_home_variables, needs_home};
use super::*;

/// Yuna's package sets its own libraries and Xwayland for Yuna alone, and names in
/// `YUNA_WRAPPED_VARIABLES` what it changed, with the caller's own value of each it found:
/// a program gets the caller's values back, and none where the caller had none.
#[test]
fn a_program_gets_back_what_the_package_changed_for_yuna() {
    let inherited = [
        ("PATH", "/package/xwayland/bin:/usr/bin"),
        ("LD_LIBRARY_PATH", "/package/libglvnd/lib"),
        (
            "__EGL_VENDOR_LIBRARY_FILENAMES",
            "/package/mesa/50_mesa.json",
        ),
        (
            "YUNA_WRAPPED_VARIABLES",
            "PATH LD_LIBRARY_PATH __EGL_VENDOR_LIBRARY_FILENAMES",
        ),
        ("YUNA_CALLER_PATH", "/usr/bin"),
    ]
    .into_iter()
    .map(|(name, value)| (OsString::from(name), OsString::from(value)));
    let environment = program_environment(
        inherited,
        Path::new("/run/user/1000/yuna-mcp-7/runtime/1"),
        Path::new("/run/user/1000/yuna-mcp-7/seat-3"),
        None,
        SeatId(3),
        &BTreeMap::new(),
    );
    assert_eq!(environment[OsStr::new("PATH")], "/usr/bin");
    for gone in [
        "LD_LIBRARY_PATH",
        "__EGL_VENDOR_LIBRARY_FILENAMES",
        "YUNA_WRAPPED_VARIABLES",
        "YUNA_CALLER_PATH",
    ] {
        assert!(!environment.contains_key(OsStr::new(gone)), "{gone}");
    }
}

#[test]
fn a_program_keeps_only_the_variables_it_needs_and_gets_its_own() {
    let inherited = [
        ("PATH", "/bin"),
        ("DISPLAY", ":0"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("WAYLAND_DISPLAY", "wayland-1"),
        ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ("LC_TIME", "fr_FR.UTF-8"),
        ("VK_ICD_FILENAMES", "/icd.json"),
        ("SSH_AUTH_SOCK", "/run/agent"),
        ("TERM", "xterm"),
    ]
    .into_iter()
    .map(|(name, value)| (OsString::from(name), OsString::from(value)));
    let added = BTreeMap::from([("GDK_BACKEND".to_owned(), "wayland".to_owned())]);
    let environment = program_environment(
        inherited,
        Path::new("/run/user/1000/yuna-mcp-7/runtime/1"),
        Path::new("/run/user/1000/yuna-mcp-7/seat-3"),
        None,
        SeatId(3),
        &added,
    );
    let names: Vec<&str> = environment
        .keys()
        .map(|name| name.to_str().expect("UTF-8"))
        .collect();
    assert_eq!(
        names,
        [
            "GDK_BACKEND",
            "LC_TIME",
            "PATH",
            "VK_ICD_FILENAMES",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "XDG_SESSION_TYPE",
            "YUNA_SEAT"
        ]
    );
    assert_eq!(
        environment[OsStr::new("WAYLAND_DISPLAY")],
        "/run/user/1000/yuna-mcp-7/seat-3"
    );
    assert_eq!(environment[OsStr::new("YUNA_SEAT")], "3");
    assert_eq!(
        environment[OsStr::new("XDG_RUNTIME_DIR")],
        "/run/user/1000/yuna-mcp-7/runtime/1"
    );
}

#[test]
fn the_agents_variables_win_but_the_seats() {
    let inherited = [(OsString::from("PATH"), OsString::from("/bin"))].into_iter();
    let added = BTreeMap::from([
        ("PATH".to_owned(), "/opt/bin".to_owned()),
        ("WAYLAND_DISPLAY".to_owned(), "elsewhere".to_owned()),
        ("YUNA_SEAT".to_owned(), "9".to_owned()),
    ]);
    let environment = program_environment(
        inherited,
        Path::new("/r"),
        Path::new("/w"),
        None,
        SeatId(2),
        &added,
    );
    assert_eq!(environment[OsStr::new("PATH")], "/opt/bin");
    assert_eq!(environment[OsStr::new("WAYLAND_DISPLAY")], "elsewhere");
    // Its seat's, whatever the agent says: it decides which seat's closing ends it.
    assert_eq!(environment[OsStr::new("YUNA_SEAT")], "2");
}

#[test]
fn a_program_gets_its_seats_x_display_and_cookie_not_yunas() {
    let inherited = [
        (OsString::from("DISPLAY"), OsString::from(":0")),
        (
            OsString::from("XAUTHORITY"),
            OsString::from("/home/user/.Xauthority"),
        ),
    ]
    .into_iter();
    let x11 = X11Display {
        number: 12,
        xauthority: PathBuf::from("/run/user/1000/yuna-mcp-7/seat-2.x11/Xauthority"),
        server: None,
    };
    let environment = program_environment(
        inherited,
        Path::new("/r"),
        Path::new("/w"),
        Some(&x11),
        SeatId(2),
        &BTreeMap::new(),
    );
    assert_eq!(environment[OsStr::new("DISPLAY")], ":12");
    assert_eq!(
        environment[OsStr::new("XAUTHORITY")],
        "/run/user/1000/yuna-mcp-7/seat-2.x11/Xauthority"
    );
    // With a DISPLAY and no bus, D-Bus's library would launch a bus of its own through X11,
    // which would hold the seat's Xwayland for ever.
    assert_eq!(
        environment[OsStr::new("DBUS_SESSION_BUS_ADDRESS")],
        "disabled:"
    );
    // The agent's win, as for WAYLAND_DISPLAY.
    let added = BTreeMap::from([("DISPLAY".to_owned(), ":5".to_owned())]);
    let environment = program_environment(
        std::iter::empty(),
        Path::new("/r"),
        Path::new("/w"),
        Some(&x11),
        SeatId(2),
        &added,
    );
    assert_eq!(environment[OsStr::new("DISPLAY")], ":5");
}

/// A seat's two buses, as `spawn` gives them to a program started with accessibility.
fn seat_buses() -> SeatBuses {
    SeatBuses {
        accessibility: "unix:path=/r/seat-2.a11y/bus".to_owned(),
        session: "unix:path=/r/seat-2.session/bus".to_owned(),
    }
}

/// With accessibility, a program gets its seat's two buses and the switches that turn its
/// toolkit on; without, the two that keep its toolkit from looking; an agent's own value of any
/// of them wins, as for every variable.
#[test]
fn a_program_gets_its_seats_bus_or_the_switches_that_keep_its_toolkit_off() {
    let mut accessible = BTreeMap::new();
    add_accessibility_variables(&mut accessible, Some(&seat_buses()), &BTreeMap::new());
    assert_eq!(
        accessible[OsStr::new(BUS_VARIABLE)],
        "unix:path=/r/seat-2.a11y/bus"
    );
    assert_eq!(
        accessible[OsStr::new("DBUS_SESSION_BUS_ADDRESS")],
        "unix:path=/r/seat-2.session/bus"
    );
    for (name, value) in ACCESSIBILITY_VARIABLES {
        assert_eq!(accessible[OsStr::new(name)], *value, "{name}");
    }
    assert!(!accessible.contains_key(OsStr::new("NO_AT_BRIDGE")));
    let mut plain = BTreeMap::new();
    add_accessibility_variables(&mut plain, None, &BTreeMap::new());
    assert_eq!(plain[OsStr::new("NO_AT_BRIDGE")], "1");
    assert_eq!(plain[OsStr::new("GTK_A11Y")], "none");
    assert!(!plain.contains_key(OsStr::new(BUS_VARIABLE)));
    // The agent's own choice stays: a GTK program asked to use AccessKit.
    let added = BTreeMap::from([("GTK_A11Y".to_owned(), "accesskit".to_owned())]);
    let mut chosen = BTreeMap::from([(OsString::from("GTK_A11Y"), OsString::from("accesskit"))]);
    add_accessibility_variables(&mut chosen, None, &added);
    assert_eq!(chosen[OsStr::new("GTK_A11Y")], "accesskit");
}

/// The whole environment of a program on seat 2, with its X display or without, with its seat's
/// buses or without, the agent's `added` given.
fn environment_of(
    x11: bool,
    buses: Option<&SeatBuses>,
    added: &BTreeMap<String, String>,
) -> BTreeMap<OsString, OsString> {
    let display = X11Display {
        number: 12,
        xauthority: PathBuf::from("/r/seat-2.x11/Xauthority"),
        server: None,
    };
    let mut environment = program_environment(
        std::iter::empty(),
        Path::new("/r"),
        Path::new("/w"),
        x11.then_some(&display),
        SeatId(2),
        added,
    );
    add_accessibility_variables(&mut environment, buses, added);
    environment
}

/// A program started with accessibility gets its seat's session bus, on which Yuna says that
/// accessibility is on: over the `disabled:` its X display sets, and without an X display too.
/// One started without gets none: `disabled:` with an X display, nothing without.
#[test]
fn a_program_with_accessibility_gets_its_seats_session_bus() {
    let session = |environment: &BTreeMap<OsString, OsString>| {
        environment
            .get(OsStr::new("DBUS_SESSION_BUS_ADDRESS"))
            .and_then(|value| value.to_str())
            .map(str::to_owned)
    };
    let none = BTreeMap::new();
    for x11 in [true, false] {
        let accessible = environment_of(x11, Some(&seat_buses()), &none);
        assert_eq!(
            session(&accessible).as_deref(),
            Some("unix:path=/r/seat-2.session/bus"),
            "with an X display: {x11}"
        );
        assert_eq!(
            accessible[OsStr::new(BUS_VARIABLE)],
            "unix:path=/r/seat-2.a11y/bus"
        );
    }
    assert_eq!(
        session(&environment_of(true, None, &none)).as_deref(),
        Some("disabled:")
    );
    assert_eq!(session(&environment_of(false, None, &none)), None);
}

/// An agent's own session bus wins over its seat's, as every variable it gives does, with an X
/// display or without; the accessibility bus is still its seat's.
#[test]
fn an_agents_own_session_bus_wins() {
    let added = BTreeMap::from([(
        "DBUS_SESSION_BUS_ADDRESS".to_owned(),
        "unix:path=/agent/bus".to_owned(),
    )]);
    for x11 in [true, false] {
        let environment = environment_of(x11, Some(&seat_buses()), &added);
        assert_eq!(
            environment[OsStr::new("DBUS_SESSION_BUS_ADDRESS")],
            "unix:path=/agent/bus",
            "with an X display: {x11}"
        );
        assert_eq!(
            environment[OsStr::new(BUS_VARIABLE)],
            "unix:path=/r/seat-2.a11y/bus"
        );
    }
    let without = environment_of(true, None, &added);
    assert_eq!(
        without[OsStr::new("DBUS_SESSION_BUS_ADDRESS")],
        "unix:path=/agent/bus"
    );
}

/// A seat's dbus-daemon gets Yuna's kept variables, no session bus and its seat's
/// `YUNA_SEAT`: never Yuna's own display, socket or bus.
#[test]
fn a_seats_daemon_gets_the_kept_variables_and_no_session_bus() {
    let inherited = [
        ("PATH", "/bin"),
        ("DISPLAY", ":0"),
        ("WAYLAND_DISPLAY", "wayland-1"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("AT_SPI_BUS_ADDRESS", "unix:path=/run/user/1000/at-spi/bus"),
    ]
    .into_iter()
    .map(|(name, value)| (OsString::from(name), OsString::from(value)));
    let environment = daemon_environment(inherited, SeatId(3));
    let names: Vec<&str> = environment
        .keys()
        .map(|name| name.to_str().expect("UTF-8"))
        .collect();
    assert_eq!(names, ["DBUS_SESSION_BUS_ADDRESS", "PATH", "YUNA_SEAT"]);
    assert_eq!(
        environment[OsStr::new("DBUS_SESSION_BUS_ADDRESS")],
        "disabled:"
    );
    assert_eq!(environment[OsStr::new("YUNA_SEAT")], "3");
}

/// A log in a file of its own, in the test's temporary folder.
fn log_in(name: &str, keeps: LogSize) -> (ProgramLog, PathBuf) {
    let path = std::env::temp_dir().join(format!("yuna-program-log-{name}-{}", std::process::id()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .expect("a log file");
    (ProgramLog::new(file, keeps), path)
}

/// A text budget no read passes: the reads of the ring, whose text's cut by its cost in a reply
/// is tested apart.
const UNCUT: usize = usize::MAX;

/// The bytes `start..end` of an output where byte `n` is `n % 251`: a prime, so that bytes
/// read at a wrong place in the ring differ.
fn output(start: u64, end: u64) -> Vec<u8> {
    (start..end).map(|n| (n % 251) as u8).collect()
}

#[test]
fn a_log_keeps_its_head_and_its_newest_bytes_by_offset() {
    let (mut log, path) = log_in("ring", LogSize::Whole);
    let size = LOG_HEAD + 3 * LOG_TAIL + 12_345;
    // Written in uneven pieces, so that pieces cross the head's end and the ring's.
    let mut written = 0;
    for piece in [100, LOG_HEAD - 50, 70_001, LOG_TAIL, 2 * LOG_TAIL] {
        let end = (written + piece).min(size);
        log.append(&output(written, end));
        written = end;
    }
    log.append(&output(written, size));
    let _ = fs::remove_file(&path);
    assert_eq!(log.size, size);
    assert_eq!(log.kept(), LOG_HEAD + LOG_TAIL);
    assert_eq!(log.dropped(), size - LOG_HEAD - LOG_TAIL);
    // The text is the bytes as UTF-8, the invalid ones replaced.
    let text = |start, end| String::from_utf8_lossy(&output(start, end)).into_owned();
    let head = log.read(Some(0), 1_000, UNCUT).expect("a read");
    assert_eq!((head.from, head.to), (0, 1_000));
    assert_eq!(head.text, text(0, 1_000));
    let edge = log.read(Some(LOG_HEAD - 10), 1_000, UNCUT).expect("a read");
    assert_eq!((edge.from, edge.to), (LOG_HEAD - 10, LOG_HEAD));
    let tail_start = size - LOG_TAIL;
    let gap = log.read(Some(LOG_HEAD + 5), 4_000, UNCUT).expect("a read");
    assert_eq!((gap.from, gap.to), (tail_start, tail_start + 4_000));
    assert_eq!(gap.text, text(tail_start, tail_start + 4_000));
    let newest = log.read(None, LOG_TAIL, UNCUT).expect("a read");
    assert_eq!((newest.from, newest.to), (tail_start, size));
    assert_eq!(newest.text, text(tail_start, size));
    let past = log.read(Some(size * 2), 10, UNCUT).expect("a read");
    assert_eq!((past.from, past.to, past.text.as_str()), (size, size, ""));
}

#[test]
fn a_short_log_keeps_everything_and_reads_across_head_and_tail() {
    let (mut log, path) = log_in("short", LogSize::Whole);
    let size = LOG_HEAD + 1_000;
    log.append(&vec![b'a'; size as usize]);
    let whole = log
        .read(Some(0), LOG_HEAD + LOG_TAIL, UNCUT)
        .expect("a read");
    let _ = fs::remove_file(&path);
    assert_eq!((whole.from, whole.to, whole.dropped), (0, size, 0));
    assert_eq!(whole.text.len(), size as usize);
    assert!(!whole.ended);
    let newest = log.read(None, 2_000, UNCUT).expect("a read");
    assert_eq!((newest.from, newest.to), (size - 2_000, size));
}

/// A log made once the logs fill their share keeps 64 KiB of each end, and its file no more.
#[test]
fn a_small_log_keeps_64_kib_of_each_end() {
    const KEPT: u64 = 64 << 10;
    let (mut log, path) = log_in("small", LogSize::Small);
    let size = 5 * KEPT + 321;
    log.append(&output(0, KEPT - 7));
    assert_eq!((log.kept(), log.may_take()), (KEPT - 7, 2 * KEPT));
    log.append(&output(KEPT - 7, size));
    let taken = fs::metadata(&path).expect("its file").len();
    let _ = fs::remove_file(&path);
    assert_eq!(
        (taken, log.kept(), log.dropped()),
        (2 * KEPT, 2 * KEPT, size - 2 * KEPT)
    );
    let text = |start, end| String::from_utf8_lossy(&output(start, end)).into_owned();
    let head = log.read(Some(0), size, UNCUT).expect("a read");
    assert_eq!((head.from, head.to, head.text), (0, KEPT, text(0, KEPT)));
    let newest = log.read(None, KEPT, UNCUT).expect("a read");
    assert_eq!((newest.from, newest.to), (size - KEPT, size));
    assert_eq!(newest.text, text(size - KEPT, size));
}

/// What `text` takes in a reply's line as a string of a result's JSON, its quotes apart, as
/// serde_json writes it: escaped in the JSON, then again in the text block.
fn written_cost(text: &str) -> usize {
    let once = serde_json::to_string(text).expect("a string serialises");
    let twice = serde_json::to_string(&once).expect("a string serialises");
    twice.len() - 6
}

/// The bytes of the first unit `decode_within` takes or leaves at the start of `bytes`: a
/// character, or an invalid sequence, which one U+FFFD stands for.
fn first_unit(bytes: &[u8]) -> usize {
    let chunk = bytes.utf8_chunks().next().expect("bytes left");
    chunk
        .valid()
        .chars()
        .next()
        .map_or(chunk.invalid().len(), char::len_utf8)
}

/// Pieces of a log that a cut may get wrong: control characters, quotes, a terminal's colour
/// codes, characters of 2 to 4 bytes, invalid bytes and sequences cut short.
fn hard_piece() -> impl proptest::strategy::Strategy<Value = Vec<u8>> {
    use proptest::prelude::*;
    prop_oneof![
        3 => any::<u8>().prop_map(|byte| vec![byte]),
        1 => Just(b"\x1b[31m".to_vec()),
        1 => Just(b"\"\\\n".to_vec()),
        1 => Just("é€😀".as_bytes().to_vec()),
        1 => Just(vec![0xF0, 0x9F, 0x98]),
        1 => Just(vec![0xE2, 0x82]),
        1 => Just(vec![0xED, 0xA0, 0x80]),
        1 => Just(vec![0xFF, 0xFE]),
        1 => Just("\u{2028}\u{FFFD}".as_bytes().to_vec()),
    ]
}

proptest::proptest! {
    /// The text is the bytes taken as lossy UTF-8, it costs its budget at most as serde_json
    /// writes it, the next character or invalid sequence would pass it, and reading on from
    /// where it stopped gives every byte once.
    #[test]
    fn a_logs_text_stops_where_its_cost_would_pass_its_budget(
        pieces in proptest::collection::vec(hard_piece(), 0..200),
        budget in 0_usize..600,
    ) {
        let bytes: Vec<u8> = pieces.concat();
        let (text, taken) = log::decode_within(&bytes, budget);
        proptest::prop_assert_eq!(&text, &String::from_utf8_lossy(&bytes[..taken]));
        proptest::prop_assert!(written_cost(&text) <= budget);
        if taken < bytes.len() {
            let next = taken + first_unit(&bytes[taken..]);
            let more = String::from_utf8_lossy(&bytes[..next]);
            proptest::prop_assert!(written_cost(&more) > budget, "{more:?}");
        }
        // A budget of 7 takes one character at least, the costliest: each read moves on.
        let budget = budget.max(7);
        let mut offset = 0;
        while offset < bytes.len() {
            let (piece, taken) = log::decode_within(&bytes[offset..], budget);
            proptest::prop_assert!(taken > 0);
            proptest::prop_assert_eq!(
                piece,
                String::from_utf8_lossy(&bytes[offset..offset + taken]).into_owned()
            );
            offset += taken;
        }
    }
}

/// `spawn log` of 1 MiB of a terminal's colour codes, and of 1 MiB with invalid UTF-8, read
/// with the most `max_bytes`: each read's text block stays within 1 MiB, and reading on from each
/// `to` gives back every byte once, as lossy UTF-8.
#[test]
fn a_logs_reads_stay_within_their_reply_and_read_on_from_to() {
    use crate::mcp::tools::{
        MAX_LOG_READ, MAX_TEXT_REPLY, log_json, log_text_budget, text_block_cost,
    };
    let colours = b"\x1b[31m".repeat((1 << 20) / 5 + 1)[..1 << 20].to_vec();
    let invalid: Vec<u8> = (0..1_u32 << 20)
        .map(|n| match n % 7 {
            0 => 0xFF,
            1 => 0xC3,
            2 => b'"',
            3 => 0x01,
            4 => 0xE2,
            5 => 0x82,
            _ => b'a',
        })
        .collect();
    for (name, bytes) in [("colours", colours), ("invalid", invalid)] {
        let (mut log, path) = log_in(name, LogSize::Whole);
        log.append(&bytes);
        let mut from = 0;
        let mut reads = 0;
        while from < bytes.len() as u64 {
            let read = log
                .read(Some(from), MAX_LOG_READ, log_text_budget())
                .expect("a read");
            let block = text_block_cost(&log_json(&read));
            assert!(block <= MAX_TEXT_REPLY, "{name}: {block}");
            assert_eq!(read.from, from, "{name}");
            assert!(read.to > from, "{name}");
            let range = from as usize..read.to as usize;
            assert_eq!(read.text, String::from_utf8_lossy(&bytes[range]), "{name}");
            if reads == 0 {
                eprintln!(
                    "{name}: the first read of {MAX_LOG_READ} bytes gives {}, a text block of {block}",
                    read.to - read.from
                );
                assert!(
                    read.to - read.from < MAX_LOG_READ,
                    "{name}: cut by its cost"
                );
            }
            from = read.to;
            reads += 1;
        }
        let _ = fs::remove_file(&path);
        assert_eq!(from, bytes.len() as u64);
        assert!(reads > 1, "{name}");
    }
}

/// The edges of the units `decode_within` takes in `bytes`, from their start: each character's,
/// and each invalid sequence's, `bytes.len()` the last.
fn unit_edges(bytes: &[u8]) -> Vec<usize> {
    let mut edges = vec![0];
    let mut edge = 0;
    while edge < bytes.len() {
        edge += first_unit(&bytes[edge..]);
        edges.push(edge);
    }
    edges
}

proptest::proptest! {
    /// The newest text is the bytes from a character's or an invalid sequence's edge to the
    /// end, as lossy UTF-8; it costs its budget at most as serde_json writes it, and starting
    /// one unit earlier would pass it.
    #[test]
    fn a_logs_newest_text_starts_where_the_rest_fits_its_budget(
        pieces in proptest::collection::vec(hard_piece(), 0..200),
        budget in 0_usize..600,
    ) {
        let bytes: Vec<u8> = pieces.concat();
        let (text, skipped) = log::decode_newest_within(&bytes, budget);
        let edges = unit_edges(&bytes);
        let at = edges.binary_search(&skipped);
        proptest::prop_assert!(at.is_ok(), "{skipped} is no unit's edge: {edges:?}");
        proptest::prop_assert_eq!(&text, &String::from_utf8_lossy(&bytes[skipped..]));
        proptest::prop_assert!(written_cost(&text) <= budget);
        if let Ok(index) = at
            && index > 0
        {
            let more = String::from_utf8_lossy(&bytes[edges[index - 1]..]);
            proptest::prop_assert!(written_cost(&more) > budget, "{more:?}");
        }
    }
}

/// `spawn log` without `from` asks for the newest bytes: when its text would pass its reply's
/// budget, it starts later, at a character's edge, and still ends at the newest byte, so that
/// a program's last line is never cut away by the colour codes before it. 1 MiB of a terminal's
/// colour codes, then the line, read with the most `max_bytes`; and the same with a character
/// of two bytes after each code, so that a character's edge is not every byte's.
#[test]
fn a_read_of_the_newest_bytes_keeps_their_end() {
    use crate::mcp::tools::{
        MAX_LOG_READ, MAX_TEXT_REPLY, log_json, log_text_budget, text_block_cost,
    };
    let colours = b"\x1b[31m".repeat((1 << 20) / 5 + 1)[..1 << 20].to_vec();
    let wide = "\x1b[31m\u{e9}".repeat((1 << 20) / 7).into_bytes();
    for (name, mut bytes) in [("newest-colours", colours), ("newest-wide", wide)] {
        bytes.extend_from_slice(b"error: X\n");
        let size = bytes.len() as u64;
        let (mut log, path) = log_in(name, LogSize::Whole);
        log.append(&bytes);
        let read = log
            .read(None, MAX_LOG_READ, log_text_budget())
            .expect("a read");
        let block = text_block_cost(&log_json(&read));
        eprintln!(
            "{name}: the newest {MAX_LOG_READ} bytes give {}, a text block of {block}",
            read.to - read.from
        );
        assert_eq!(read.to, size, "{name}");
        assert!(read.text.ends_with("error: X\n"), "{name}");
        assert!(written_cost(&read.text) <= log_text_budget(), "{name}");
        assert!(block <= MAX_TEXT_REPLY, "{name}: {block}");
        assert!(read.from > size - MAX_LOG_READ, "{name}: cut by its cost");
        let kept = &bytes[read.from as usize..];
        assert!(
            std::str::from_utf8(kept).is_ok(),
            "{name}: {} is no character's edge",
            read.from
        );
        assert_eq!(read.text, String::from_utf8_lossy(kept), "{name}");
        // A read from its `from` gives the same, cut at its end only where it would pass.
        let again = log
            .read(Some(read.from), MAX_LOG_READ, log_text_budget())
            .expect("a read");
        let _ = fs::remove_file(&path);
        assert_eq!((again.from, again.to), (read.from, size), "{name}");
    }
}

#[test]
fn only_yuna_mcps_folders_are_swept() {
    assert!(PROGRAMS_FOLDER.names("yuna-mcp-123"));
    assert!(PROGRAMS_FOLDER.names("yuna-mcp-123-4"));
    // The random name a folder takes when its own is taken.
    assert!(PROGRAMS_FOLDER.names("yuna-mcp-123-18446744073709551615"));
    for other in [
        "yuna-mcp-",
        "yuna-mcp-12-",
        "yuna-mcp-+12",
        "yuna-mcp-test-tree-12",
        "yuna-mcp-12-a",
        ".yuna-mcp-12-starting",
        ".yuna-mcp-12-18446744073709551615-starting",
        "wayland-1",
        "yuna-mcp-homes-12",
    ] {
        assert!(!PROGRAMS_FOLDER.names(other), "{other}");
    }
}

/// A folder still being made, which a crash may leave, is swept by its kind's name alone:
/// `.<prefix><pid>-<n>-starting`, both numbers whole.
#[test]
fn a_folder_being_made_is_named_by_its_kind_alone() {
    assert!(PROGRAMS_FOLDER.names_staging(".yuna-mcp-12-18446744073709551615-starting"));
    assert!(HOMES_FOLDER.names_staging(".yuna-mcp-homes-12-345-starting"));
    for other in [
        ".yuna-mcp-12-starting",
        ".yuna-mcp-12--starting",
        ".yuna-mcp--5-starting",
        ".yuna-mcp-12-5-6-starting",
        ".yuna-mcp-12-a-starting",
        ".yuna-mcp-12-5",
        "yuna-mcp-12-5-starting",
        "yuna-mcp-12",
        ".yuna-mcp-homes-12-5-starting",
    ] {
        assert!(!PROGRAMS_FOLDER.names_staging(other), "{other}");
    }
    for other in [
        ".yuna-mcp-12-5-starting",
        ".yuna-mcp-homes-12-starting",
        "yuna-mcp-homes-12",
    ] {
        assert!(!HOMES_FOLDER.names_staging(other), "{other}");
    }
}

/// The homes' folders are swept by their own names, never a programs' folder; the fatal path
/// takes its own process's alone.
#[test]
fn only_yuna_mcps_homes_are_swept_and_its_own_named() {
    assert!(HOMES_FOLDER.names("yuna-mcp-homes-123"));
    assert!(HOMES_FOLDER.names("yuna-mcp-homes-123-4"));
    assert!(HOMES_FOLDER.names("yuna-mcp-homes-123-18446744073709551615"));
    for other in [
        "yuna-mcp-123",
        "yuna-mcp-homes-",
        "yuna-mcp-homes-12-",
        "yuna-mcp-homes-notes",
        ".yuna-mcp-homes-12-starting",
        ".yuna-mcp-homes-12-18446744073709551615-starting",
    ] {
        assert!(!HOMES_FOLDER.names(other), "{other}");
    }
    assert!(HOMES_FOLDER.names_for("yuna-mcp-homes-123", 123));
    assert!(HOMES_FOLDER.names_for("yuna-mcp-homes-123-2", 123));
    assert!(HOMES_FOLDER.names_for("yuna-mcp-homes-123-18446744073709551615", 123));
    for other in [
        "yuna-mcp-homes-1234",
        "yuna-mcp-homes-12",
        "yuna-mcp-homes-124-1",
    ] {
        assert!(!HOMES_FOLDER.names_for(other, 123), "{other}");
    }
}

/// A program's home is its seat's: `HOME` and the four XDG base folders in it, the defaults of
/// the XDG base directory specification, each one the agent names its own; the user's never
/// reach it, and the system's folders stay Yuna's. A program whose agent names all five needs
/// no home.
#[test]
fn a_program_gets_its_seats_home_and_keeps_the_systems_folders() {
    let inherited = [
        ("HOME", "/home/user"),
        ("XDG_CONFIG_HOME", "/home/user/.config"),
        ("XDG_DATA_HOME", "/home/user/.local/share"),
        ("XDG_CACHE_HOME", "/home/user/.cache"),
        ("XDG_STATE_HOME", "/home/user/.local/state"),
        ("XDG_CONFIG_DIRS", "/etc/xdg"),
        ("XDG_DATA_DIRS", "/usr/share"),
    ]
    .into_iter()
    .map(|(name, value)| (OsString::from(name), OsString::from(value)));
    let added = BTreeMap::from([("XDG_CACHE_HOME".to_owned(), "/own/cache".to_owned())]);
    let mut environment = program_environment(
        inherited,
        Path::new("/r"),
        Path::new("/w"),
        None,
        SeatId(3),
        &added,
    );
    let home = Path::new("/tmp/yuna-mcp-homes-7/seat-3");
    add_home_variables(&mut environment, home, &added);
    let variable = |name: &str| environment[OsStr::new(name)].to_str().expect("UTF-8");
    assert_eq!(variable("HOME"), "/tmp/yuna-mcp-homes-7/seat-3");
    assert_eq!(
        variable("XDG_CONFIG_HOME"),
        "/tmp/yuna-mcp-homes-7/seat-3/.config"
    );
    assert_eq!(
        variable("XDG_DATA_HOME"),
        "/tmp/yuna-mcp-homes-7/seat-3/.local/share"
    );
    assert_eq!(variable("XDG_CACHE_HOME"), "/own/cache");
    assert_eq!(
        variable("XDG_STATE_HOME"),
        "/tmp/yuna-mcp-homes-7/seat-3/.local/state"
    );
    assert_eq!(variable("XDG_CONFIG_DIRS"), "/etc/xdg");
    assert_eq!(variable("XDG_DATA_DIRS"), "/usr/share");

    assert!(needs_home(&added));
    let all: BTreeMap<String, String> = [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ]
    .into_iter()
    .map(|name| (name.to_owned(), format!("/own/{name}")))
    .collect();
    assert!(!needs_home(&all));
    let environment = program_environment(
        std::iter::once((OsString::from("HOME"), OsString::from("/home/user"))),
        Path::new("/r"),
        Path::new("/w"),
        None,
        SeatId(3),
        &all,
    );
    assert_eq!(environment[OsStr::new("HOME")], "/own/HOME");
}
