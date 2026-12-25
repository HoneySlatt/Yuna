//! How Yuna locks what only its own thread holds: the data of a protocol's object, which
//! wayland-server asks to be shareable between threads.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `mutex`, which only Yuna's thread holds: a panic while it was held is fatal to Yuna
/// already (ADR-0080), so a poisoned lock is read as it is.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
