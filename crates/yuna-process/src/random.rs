//! Random bytes from the kernel, through `getrandom(2)`: a system call rather than a device file,
//! so that a sandbox whose `/dev` lacks the random devices still gets them.

use std::io;

use rustix::io::Errno;
use rustix::rand::{GetRandomFlags, getrandom};

/// Fills `buffer` with random bytes from the kernel's random source, `getrandom` without flags,
/// which blocks only until the kernel's pool is first initialised, early in the machine's boot,
/// and never after. A call a signal interrupts is made again, and a short read is completed by
/// another call, so that the whole buffer is filled or an error is returned. An empty buffer
/// succeeds at once.
pub fn fill_random(buffer: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        match getrandom(&mut buffer[filled..], GetRandomFlags::empty()) {
            // Never seen: the kernel gives at least one byte to a non-empty buffer, or fails. A
            // zero would otherwise call it again forever.
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "getrandom gave no bytes",
                ));
            }
            Ok(read) => filled += read,
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_fills_of_16_bytes_differ() {
        let mut first = [0; 16];
        let mut second = [0; 16];
        fill_random(&mut first).expect("16 random bytes");
        fill_random(&mut second).expect("16 more");
        // Two draws of 128 bits are equal with a chance of 2^-128.
        assert_ne!(first, second);
    }

    #[test]
    fn an_empty_buffer_is_filled_at_once() {
        fill_random(&mut []).expect("no bytes");
    }
}
