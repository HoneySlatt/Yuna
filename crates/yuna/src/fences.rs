//! The fences Yuna waits for: that of a client's drawing in a buffer it committed
//! ([ADR-0211](../../../docs/adr/0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md)).
//!
//! A fence is a descriptor that becomes readable once, when the work it stands for is done. All
//! those waited for are in one epoll, which the event loop watches as a single source
//! ([`Source::ClientFence`](crate::rest::Source::ClientFence)): nothing asks a fence again and
//! again, and with none waited for, nothing wakes. This module knows no surface: who waits for
//! which fence is the caller's ([`FenceId`]).

#![expect(
    unsafe_code,
    reason = "the kernel gives a dma-buf's fence by a call rustix has no function for"
)]

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

use rustix::event::{PollFd, PollFlags, epoll, poll};
use rustix::ioctl::{Opcode, Updater, ioctl, opcode};
use rustix::time::Timespec;

const AT_ONCE: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 0,
};

/// How many fences one look at the epoll takes. The epoll stays readable while others are done, so
/// the loop looks again.
const AT_A_TIME: usize = 64;

/// A fence waited for: its number, never given again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FenceId(u64);

/// The fences waited for.
#[derive(Debug)]
pub(crate) struct Fences {
    epoll: OwnedFd,
    last: u64,
    waited: HashMap<FenceId, OwnedFd>,
}

impl Fences {
    pub(crate) fn new() -> io::Result<Fences> {
        Ok(Fences {
            epoll: epoll::create(epoll::CreateFlags::CLOEXEC)?,
            last: 0,
            waited: HashMap::new(),
        })
    }

    /// A descriptor readable while a fence waited for is done, for the event loop.
    pub(crate) fn readiness(&self) -> io::Result<OwnedFd> {
        self.epoll.try_clone()
    }

    /// Waits for `fence`. None if it is done already, or cannot be waited for, which is logged: its
    /// work is then taken as done, so that nothing waits for ever.
    pub(crate) fn wait(&mut self, fence: OwnedFd) -> Option<FenceId> {
        match is_done(&fence) {
            Ok(false) => {}
            Ok(true) => return None,
            Err(error) => {
                tracing::warn!(%error, "a client's fence cannot be read: taken as done");
                return None;
            }
        }
        let id = FenceId(self.last + 1);
        let data = epoll::EventData::new_u64(id.0);
        if let Err(error) = epoll::add(&self.epoll, &fence, data, epoll::EventFlags::IN) {
            tracing::warn!(%error, "a client's fence cannot be waited for: taken as done");
            return None;
        }
        self.last = id.0;
        self.waited.insert(id, fence);
        Some(id)
    }

    /// Puts in `done` the fences done since the last call, at most [`AT_A_TIME`], and stops waiting
    /// for them.
    pub(crate) fn take_done(&mut self, done: &mut Vec<FenceId>) -> io::Result<()> {
        let mut events = [const {
            epoll::Event {
                flags: epoll::EventFlags::empty(),
                data: epoll::EventData::new_u64(0),
            }
        }; AT_A_TIME];
        let count = epoll::wait(&self.epoll, &mut events[..], Some(&AT_ONCE))?;
        for event in &events[..count] {
            let id = FenceId(event.data.u64());
            self.forget(id);
            done.push(id);
        }
        Ok(())
    }

    /// Stops waiting for a fence. Nothing if it is no longer waited for.
    pub(crate) fn forget(&mut self, id: FenceId) {
        if let Some(fence) = self.waited.remove(&id) {
            // Closing it is not enough while another copy of the descriptor is open.
            if let Err(error) = epoll::delete(&self.epoll, &fence) {
                tracing::warn!(%error, "a client's fence stays in Yuna's epoll");
            }
        }
    }

    pub(crate) fn waited(&self) -> usize {
        self.waited.len()
    }
}

/// Whether the work a fence stands for is done; for a dma-buf, whether it can be read.
pub(crate) fn is_done(fence: impl AsFd) -> rustix::io::Result<bool> {
    let mut asked = [PollFd::new(&fence, PollFlags::IN)];
    Ok(poll(&mut asked, Some(&AT_ONCE))? > 0)
}

/// The kernel's `struct dma_buf_export_sync_file` (`linux/dma-buf.h`).
#[repr(C)]
struct ExportSyncFile {
    flags: u32,
    fd: RawFd,
}

/// `DMA_BUF_SYNC_READ`: the fences one waits for before reading, those of the writes.
const TO_READ: u32 = 1;
/// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`.
const EXPORT_SYNC_FILE: Opcode = opcode::read_write::<ExportSyncFile>(b'b', 2);

/// The fence of the drawing in `file` that a GPU has not done: of all it was given so far, and of
/// nothing given later, which could put it off without end. None if nothing is left to do, as in a
/// file that is no dma-buf, or if the kernel cannot tell (older than Linux 6.0): a frame then waits
/// for the drawing as if nothing held its commit.
pub(crate) fn pending_drawing(file: BorrowedFd<'_>) -> Option<OwnedFd> {
    if is_done(file) != Ok(false) {
        return None;
    }
    export_sync_file(file)
        .inspect_err(|error| tracing::debug!(%error, "a buffer's fence cannot be had"))
        .ok()
}

fn export_sync_file(dmabuf: BorrowedFd<'_>) -> rustix::io::Result<OwnedFd> {
    let mut asked = ExportSyncFile {
        flags: TO_READ,
        fd: -1,
    };
    // SAFETY: the opcode is the kernel's for this structure, which the call reads and writes; a
    // file of another kind answers with an error and touches nothing.
    unsafe { ioctl(dmabuf, Updater::<EXPORT_SYNC_FILE, _>::new(&mut asked)) }?;
    // SAFETY: the call succeeded, so it wrote a descriptor made for its caller alone.
    Ok(unsafe { OwnedFd::from_raw_fd(asked.fd) })
}

#[cfg(test)]
mod tests {
    use rustix::event::{EventfdFlags, eventfd};
    use rustix::fs::{MemfdFlags, memfd_create};

    use super::*;

    fn fence() -> OwnedFd {
        eventfd(0, EventfdFlags::CLOEXEC).expect("an eventfd")
    }

    fn signal(fence: &OwnedFd) {
        rustix::io::write(fence, &1u64.to_ne_bytes()).expect("the fence signalled");
    }

    fn done(fences: &mut Fences) -> Vec<FenceId> {
        let mut done = Vec::new();
        fences.take_done(&mut done).expect("the epoll read");
        done
    }

    #[test]
    fn a_fence_is_done_once() {
        let mut fences = Fences::new().expect("an epoll");
        let (first, second) = (fence(), fence());
        let keep = first.try_clone().expect("a copy");
        let first_id = fences.wait(first).expect("waited for");
        let second_id = fences.wait(second).expect("waited for");
        assert_ne!(first_id, second_id);
        assert_eq!(done(&mut fences), []);
        signal(&keep);
        assert_eq!(done(&mut fences), [first_id]);
        assert_eq!(done(&mut fences), []);
        assert_eq!(fences.waited(), 1);
    }

    #[test]
    fn a_fence_done_already_is_not_waited_for() {
        let mut fences = Fences::new().expect("an epoll");
        let fence = fence();
        signal(&fence);
        assert_eq!(fences.wait(fence), None);
        assert_eq!(fences.waited(), 0);
    }

    /// Though a copy of its descriptor is open elsewhere, as its maker's is.
    #[test]
    fn a_fence_forgotten_wakes_nothing() {
        let mut fences = Fences::new().expect("an epoll");
        let fence = fence();
        let keep = fence.try_clone().expect("a copy");
        let id = fences.wait(fence).expect("waited for");
        fences.forget(id);
        signal(&keep);
        let readiness = fences.readiness().expect("the epoll's copy");
        assert_eq!(is_done(&readiness), Ok(false));
        assert_eq!(done(&mut fences), []);
        fences.forget(id);
    }

    /// More done at once than one look takes: the epoll stays readable until all are taken.
    #[test]
    fn every_fence_done_is_taken_in_the_end() {
        let mut fences = Fences::new().expect("an epoll");
        let one = fence();
        for _ in 0..=AT_A_TIME {
            let fence = one.try_clone().expect("a copy");
            fences.wait(fence).expect("waited for");
        }
        signal(&one);
        let readiness = fences.readiness().expect("the epoll's copy");
        let mut taken = 0;
        while is_done(&readiness) == Ok(true) {
            taken += done(&mut fences).len();
        }
        assert_eq!((taken, fences.waited()), (AT_A_TIME + 1, 0));
    }

    #[test]
    fn a_file_that_is_no_dma_buf_has_no_fence() {
        let file = memfd_create("yuna-fences", MemfdFlags::CLOEXEC).expect("a memfd");
        assert!(pending_drawing(file.as_fd()).is_none());
        assert_eq!(
            export_sync_file(file.as_fd()).err(),
            Some(rustix::io::Errno::NOTTY)
        );
    }
}
