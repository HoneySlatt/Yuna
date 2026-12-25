//! JSON lines, the framing MCP's stdio and the IPC socket share: one message per line, read from
//! the client and written back ([survey](../../../../docs/survey.md#agents-and-mcp),
//! [ADR-0184](../../../../docs/adr/0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md)).
//! Bounded both ways: a line over [`MAX_LINE`] ends the connection, and replies wait in a queue
//! whose length each server reads to stop reading requests while its client does not read its
//! replies: MCP's past [`MAX_QUEUED_OUTPUT`](crate::mcp::MAX_QUEUED_OUTPUT), the socket's as soon
//! as one reply waits, and a subscriber's next message is queued only once the last was written
//! whole.

use std::io;
use std::os::fd::AsFd;

use serde_json::Value;

/// The longest line accepted, newline excluded: 1 MiB, for MCP and the IPC socket alike. A request
/// is a few hundred bytes; a line past this is a client gone wrong, and ends the connection.
pub const MAX_LINE: usize = 1 << 20;

/// A line that passed its reader's bound, [`MAX_LINE`] unless another was given.
#[derive(Debug, PartialEq, Eq)]
pub struct LineTooLong;

/// Cuts the bytes read into lines.
#[derive(Debug)]
pub struct LineReader {
    /// What was read and is not yet a whole line.
    partial: Vec<u8>,
    /// The longest line it takes, its newline excluded.
    longest: usize,
}

impl Default for LineReader {
    /// A reader of requests, [`MAX_LINE`] at most each.
    fn default() -> LineReader {
        LineReader::with_longest(MAX_LINE)
    }
}

impl LineReader {
    /// A reader of lines of `longest` bytes at most: the front's, of its Yunas' replies.
    pub fn with_longest(longest: usize) -> LineReader {
        LineReader {
            partial: Vec::new(),
            longest,
        }
    }

    /// Adds `bytes` and appends each line they complete to `lines`, without its `\n` and a `\r`
    /// before it. Empty lines are skipped. Fails once the line being read passes the reader's
    /// bound.
    pub fn push(&mut self, bytes: &[u8], lines: &mut Vec<Vec<u8>>) -> Result<(), LineTooLong> {
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|&byte| byte == b'\n') {
            self.partial.extend_from_slice(&rest[..end]);
            rest = &rest[end + 1..];
            let mut line = std::mem::take(&mut self.partial);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > self.longest {
                return Err(LineTooLong);
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        self.partial.extend_from_slice(rest);
        if self.partial.len() > self.longest {
            return Err(LineTooLong);
        }
        Ok(())
    }

    /// Whether part of a line waits for its newline.
    pub fn has_partial_line(&self) -> bool {
        !self.partial.is_empty()
    }
}

/// The most memory an [`OutputQueue`] keeps once all it held is written: 1 MiB, more than a
/// burst of ordinary replies takes. A larger buffer, grown by a capture's 5 MB line or by
/// MCP's 16 MiB of replies a client did not read, is freed then, rather than held for the
/// connection's life.
const KEPT_CAPACITY: usize = 1 << 20;

/// The replies waiting to be written, in order.
#[derive(Debug, Default)]
pub struct OutputQueue {
    bytes: Vec<u8>,
    /// How much of `bytes` is written already.
    written: usize,
}

impl OutputQueue {
    /// Queues `message` as one line. serde_json writes no raw newline in compact form: those in
    /// strings are escaped.
    pub fn push(&mut self, message: &Value) {
        // A `Value` always serialises: its keys are strings.
        if serde_json::to_writer(&mut self.bytes, message).is_ok() {
            self.bytes.push(b'\n');
        }
    }

    /// Queues `line` as it is: JSON in compact form, written by serde_json, which holds no raw
    /// newline.
    pub fn push_line(&mut self, line: impl AsRef<[u8]>) {
        let line = line.as_ref();
        // Room for the newline too, reserved with the line: pushed after it, it would double a
        // buffer that the line alone filled, 5 MB more for a capture's line in an empty queue.
        self.bytes.reserve(line.len() + 1);
        self.bytes.extend_from_slice(line);
        self.bytes.push(b'\n');
    }

    /// Queues the line that `parts` make, one after the other, as [`OutputQueue::push_line`] does.
    pub fn push_joined(&mut self, parts: &[&[u8]]) {
        let length: usize = parts.iter().map(|part| part.len()).sum();
        self.bytes.reserve(length + 1);
        for part in parts {
            self.bytes.extend_from_slice(part);
        }
        self.bytes.push(b'\n');
    }

    /// Bytes waiting to be written.
    pub fn len(&self) -> usize {
        self.bytes.len() - self.written
    }

    /// Whether nothing waits.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Takes the lines that wait, their newlines apart. For tests without a descriptor.
    #[cfg(test)]
    pub fn take_lines(&mut self) -> Vec<Vec<u8>> {
        let waiting = std::mem::take(self);
        waiting.bytes[waiting.written..]
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    }

    /// Writes what waits to `fd`, which must not block, until it is all written or `fd` is full;
    /// once all is written, frees a buffer past [`KEPT_CAPACITY`]. Fails when the reader has gone.
    pub fn write_to(&mut self, fd: impl AsFd) -> io::Result<()> {
        while self.written < self.bytes.len() {
            match rustix::io::write(&fd, &self.bytes[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => self.written += count,
                Err(rustix::io::Errno::AGAIN) => break,
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        if self.written == self.bytes.len() {
            if self.bytes.capacity() > KEPT_CAPACITY {
                self.bytes = Vec::new();
            } else {
                self.bytes.clear();
            }
            self.written = 0;
        } else if self.written > self.bytes.len() / 2 {
            // Keeps the buffer from growing with what was written already.
            self.bytes.drain(..self.written);
            self.written = 0;
        }
        Ok(())
    }
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "a test's threads are not Yuna's tasks (ADR-0152)"
)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines_of(chunks: &[&[u8]]) -> (Vec<Vec<u8>>, LineReader) {
        let mut reader = LineReader::default();
        let mut lines = Vec::new();
        for chunk in chunks {
            reader.push(chunk, &mut lines).expect("short lines");
        }
        (lines, reader)
    }

    #[test]
    fn lines_are_cut_across_reads_without_their_ends() {
        let (lines, reader) = lines_of(&[b"{\"a\"", b":1}\n{\"b\":2}\r\n\n{\"c\""]);
        assert_eq!(lines, vec![b"{\"a\":1}".to_vec(), b"{\"b\":2}".to_vec()]);
        assert!(reader.has_partial_line());
    }

    #[test]
    fn a_line_over_the_limit_fails_with_or_without_its_newline() {
        let mut reader = LineReader::default();
        let mut lines = Vec::new();
        let long = vec![b'x'; MAX_LINE + 1];
        assert_eq!(reader.push(&long, &mut lines), Err(LineTooLong));
        let mut reader = LineReader::default();
        let mut exact = vec![b'x'; MAX_LINE];
        exact.push(b'\n');
        assert_eq!(reader.push(&exact, &mut lines), Ok(()));
        assert_eq!(lines.len(), 1);
        let mut reader = LineReader::default();
        assert_eq!(reader.push(&vec![b'x'; MAX_LINE], &mut lines), Ok(()));
        assert_eq!(reader.push(b"x\n", &mut lines), Err(LineTooLong));
    }

    #[test]
    fn a_queued_message_is_one_line_even_with_newlines_in_its_strings() {
        let mut queue = OutputQueue::default();
        queue.push(&json!({"text": "two\nlines"}));
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        queue.write_to(&ours).expect("written");
        assert!(queue.is_empty());
        drop(ours);
        let mut written = String::new();
        io::Read::read_to_string(&mut &theirs, &mut written).expect("read");
        assert_eq!(written, "{\"text\":\"two\\nlines\"}\n");
    }

    #[test]
    fn a_full_reader_keeps_the_rest_queued_and_in_order() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        ours.set_nonblocking(true).expect("non-blocking");
        let mut queue = OutputQueue::default();
        let big = "y".repeat(64 * 1024);
        for index in 0..64 {
            queue.push(&json!({"index": index, "text": big}));
        }
        queue.write_to(&ours).expect("partly written");
        assert!(!queue.is_empty(), "a socket's buffer is smaller than 4 MiB");
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            io::Read::read_to_end(&mut &theirs, &mut all).expect("read");
            all
        });
        while !queue.is_empty() {
            queue.write_to(&ours).expect("written");
            std::thread::yield_now();
        }
        drop(ours);
        let all = reader.join().expect("the reader");
        let indices: Vec<u64> = all
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let value: Value = serde_json::from_slice(line).expect("a JSON line");
                value["index"].as_u64().expect("an index")
            })
            .collect();
        assert_eq!(indices, (0..64).collect::<Vec<u64>>());
    }

    /// A line past 1 MiB, a capture's, takes its length and its newline alone in an empty
    /// queue, and once written the queue frees its buffer; a small one keeps it.
    #[test]
    fn a_large_buffer_is_freed_once_written_and_a_small_one_kept() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        ours.set_nonblocking(true).expect("non-blocking");
        let reader = std::thread::spawn(move || {
            let mut all = Vec::new();
            io::Read::read_to_end(&mut &theirs, &mut all).expect("read");
            all
        });
        let mut queue = OutputQueue::default();
        let line = "y".repeat(5_000_000);
        queue.push_line(&line);
        assert_eq!(queue.bytes.capacity(), line.len() + 1);
        while !queue.is_empty() {
            queue.write_to(&ours).expect("written");
            std::thread::yield_now();
        }
        assert!(
            queue.bytes.capacity() <= KEPT_CAPACITY,
            "{}",
            queue.bytes.capacity()
        );
        queue.push(&json!({"text": "short"}));
        // The reader may not have emptied the socket yet.
        while !queue.is_empty() {
            queue.write_to(&ours).expect("written");
            std::thread::yield_now();
        }
        assert!(queue.bytes.capacity() > 0, "a small buffer is kept");
        drop(ours);
        let all = reader.join().expect("the reader");
        assert_eq!(all.len(), line.len() + 1 + "{\"text\":\"short\"}\n".len());
    }
}
