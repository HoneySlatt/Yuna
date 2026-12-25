//! What the fuzz targets run on the bytes they are given (`fuzz/`): Yuna's own readings of what a
//! bus sends, and what must hold of them. The tests run them too, on the targets' seeds, so that
//! neither rots between two weekly runs.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

use zbus::wire::{OwnedObjectPath, OwnedVariant};

use super::connection::Connection;
use super::message::{FRAME_PREFIX, Message};

/// Reads `bytes` as one message: as they are; then with the two lengths of its header made
/// theirs, so that most reach the parser of the header and of the body, not the check of the
/// frame alone.
///
/// # Panics
///
/// When a message Yuna read, then encoded, is read otherwise.
pub fn message(bytes: &[u8]) {
    read(bytes);
    if let Some(framed) = framed(bytes) {
        read(&framed);
    }
}

/// `bytes` with a header whose lengths name them all, as their byte order writes them; none when
/// they are too few for a header.
fn framed(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut framed = bytes.to_vec();
    let fixed = bytes.get(..FRAME_PREFIX)?;
    let word = |at: usize| [fixed[at], fixed[at + 1], fixed[at + 2], fixed[at + 3]];
    let big_endian = fixed[0] == b'B';
    let after_header = bytes.len() - FRAME_PREFIX;
    let named = if big_endian {
        u32::from_be_bytes(word(12))
    } else {
        u32::from_le_bytes(word(12))
    };
    let fields = named as usize % (after_header + 1);
    let body_start = (FRAME_PREFIX + fields).next_multiple_of(8);
    framed.resize(framed.len().max(body_start), 0);
    let body = framed.len() - body_start;
    for (at, length) in [(4, body), (12, fields)] {
        let length = u32::try_from(length).ok()?;
        framed[at..at + 4].copy_from_slice(&if big_endian {
            length.to_be_bytes()
        } else {
            length.to_le_bytes()
        });
    }
    Some(framed)
}

/// Reads `bytes` as Yuna reads a message, its body as each type Yuna asks of one; what it read
/// and may send comes back with the same header.
fn read(bytes: &[u8]) {
    let Ok(message) = Message::decode(bytes) else {
        return;
    };
    let _ = message.body::<()>("");
    let _ = message.body::<bool>("b");
    let _ = message.body::<i32>("i");
    let _ = message.body::<u32>("u");
    let _ = message.body::<Vec<u32>>("au");
    let _ = message.body::<(i32, i32, i32, i32)>("(iiii)");
    let _ = message.body::<(String, String)>("ss");
    let _ = message.body::<(String, String, String)>("sss");
    let _ = message.body::<(String, OwnedObjectPath)>("(so)");
    let _ = message.body::<Vec<(String, OwnedObjectPath)>>("a(so)");
    let _ = message.body::<OwnedVariant>("v");
    let _ = message.error_text();
    if let Ok(encoded) = message.encode(message.serial) {
        let again = Message::decode(&encoded).expect("a message Yuna encoded is read");
        assert_eq!(header(&again), header(&message));
    }
}

/// A message's header, but for its signature: zbus reads `((so))` and `(so)` alike.
fn header(message: &Message) -> impl PartialEq + std::fmt::Debug + '_ {
    (
        (message.kind, message.flags, message.serial),
        (&message.path, &message.interface, &message.member),
        (&message.error_name, message.reply_serial),
        (&message.destination, &message.sender),
    )
}

/// Reads `bytes` as what a bus sends on a connection, its answer to the authentication first:
/// whole, then in pieces whose size the first byte gives.
///
/// # Panics
///
/// When the two readings differ: in their messages, or in whether the connection goes on.
pub fn stream(bytes: &[u8]) {
    let Some((&size, sent)) = bytes.split_first() else {
        return;
    };
    let whole = received(sent, sent.len().max(1));
    let pieces = received(sent, usize::from(size) + 1);
    assert_eq!(whole, pieces);
}

/// The most written at once: less than a socket holds, so that no write waits for its reader.
const MAX_PIECE: usize = 64 * 1024;

/// What a connection gives of `sent`, written `size` bytes at a time, each read before the next:
/// its messages and the name it was given; none once it failed.
fn received(sent: &[u8], size: usize) -> Option<(Vec<Message>, Option<String>)> {
    let (ours, mut bus) = UnixStream::pair().expect("a pair of sockets");
    let mut connection = Connection::over(OwnedFd::from(ours)).expect("a connection");
    let mut messages = Vec::new();
    for piece in sent.chunks(size.min(MAX_PIECE)) {
        bus.write_all(piece).expect("the socket takes a piece");
        messages.extend(connection.read().ok()?);
    }
    let name = connection.unique_name().map(str::to_owned);
    Some((messages, name))
}
