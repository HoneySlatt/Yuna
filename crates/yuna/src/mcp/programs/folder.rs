//! The folders a `yuna mcp` makes for itself, of two kinds ([`FolderKind`]): its programs'
//! folder, `yuna-mcp-<pid>` in `XDG_RUNTIME_DIR`, which holds its seats' sockets, its programs'
//! logs and runtime folders; and its seats' homes' folder, `yuna-mcp-homes-<pid>` in `TMPDIR` or
//! `/tmp` (`homes.rs`). Each is removed when Yuna stops, and on its fatal path.
//!
//! **Its locks.** A folder is locked from the moment it exists until its Yuna ends: right after
//! its `mkdir`, Yuna opens it and takes its `flock`, on the folder itself, which its rename to its
//! name keeps; then its [`LOCK_FILE`] is made inside, locked too ([`FolderLocks`]). The kernel
//! releases both at any end of the process, SIGKILL included, and in any PID namespace.
//!
//! **Its sweep.** `yuna mcp`'s front, at its start and after one of its seats' Yunas was killed
//! (`front/`), and a server run alone, at its start, removes each of its kind's folders, and each
//! folder still being made, whose locks it can take, with them held, so that no other sweep or Yuna
//! takes it meanwhile: the folders a Yuna killed by SIGKILL left, a folder whose making a crash
//! cut, or one a program made again at a name Yuna's had. A folder whose own lock is held is a
//! living Yuna's; one whose lock file's lock is held, a Yuna's older than the folder's lock. A
//! folder is never removed by its pid alone, a link is never followed, and a folder another user
//! owns, in a `/tmp` every user shares, is left.
//!
//! In such a shared `/tmp`, another user may take a name Yuna would take, which Yuna cannot
//! remove: a name that holds Yuna's pid alone can be foreseen, so that the name a folder is made
//! under holds a random number before its `-starting`, and the one it takes when its own is taken
//! ends with one.
//!
//! Its neighbours: `mod.rs` makes the programs' folder (`Programs::new`) and removes it;
//! `homes.rs` makes the homes' folder; `processes.rs` removes both on the fatal path.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};

use super::processes::any_alive;

/// The file in a `yuna mcp`'s folder whose lock it holds while it lives (`flock`, through
/// [`File::try_lock`]), beside the folder's own: what a Yuna older than the folder's lock reads
/// alone, and what decides on a file system that refuses a folder's lock.
pub const LOCK_FILE: &str = "lock";

/// How many times a folder is made again when another's sweep took it in the instant between its
/// `mkdir` and its lock: each try takes another random name.
const MAKE_TRIES: usize = 8;

/// A kind of folder a `yuna mcp` makes for itself in a parent folder, `<prefix><pid>`,
/// readable by its user alone and locked while it lives.
#[derive(Debug)]
pub(super) struct FolderKind {
    /// The start of its name, before Yuna's pid.
    pub prefix: &'static str,
    /// The folders made inside it.
    pub inner: &'static [&'static str],
}

/// The folder of a `yuna mcp`'s seats' sockets, programs' logs and runtime folders, in
/// `XDG_RUNTIME_DIR`.
pub(super) const PROGRAMS_FOLDER: FolderKind = FolderKind {
    prefix: "yuna-mcp-",
    inner: &["logs", "runtime"],
};

/// The folder of a `yuna mcp`'s seats' throwaway homes, in `TMPDIR` or `/tmp`
/// ([ADR-0105](../../../../../docs/adr/0105-an-agents-programs-on-a-throwaway-home.md)).
pub(super) const HOMES_FOLDER: FolderKind = FolderKind {
    prefix: "yuna-mcp-homes-",
    inner: &[],
};

/// What holds a `yuna mcp`'s folder while it lives: the folder itself, open and locked, and its
/// [`LOCK_FILE`], locked. Dropped, both locks go, as they do at any end of the process.
#[derive(Debug)]
pub(super) struct FolderLocks {
    /// The folder itself, open, its lock held, unless its file system refuses a folder's lock:
    /// its inode stays its own while Yuna lives, even once the folder is removed, so that a
    /// folder another process puts at its path is never taken for it.
    pub folder: File,
    /// Its lock file, locked.
    _lock: File,
}

/// What a folder's lock answered.
enum Locked {
    /// Taken: this process holds it.
    Taken,
    /// Another holds it.
    Held,
    /// Its file system refuses a folder's lock: the lock file alone decides.
    Refused(io::Error),
}

impl FolderKind {
    /// Makes this kind's folder in `parent`, locked, with its inner folders and its locked
    /// [`LOCK_FILE`]; returns its path and its locks, which this Yuna holds for as long as it
    /// lives. It is made under a name of its own, `.<prefix><pid>-<random>-starting`, locked at
    /// once, then given its name ([`FolderKind::name_folder`]). Another's sweep that took it in
    /// the instant before its lock leaves it gone, or going: it is made again under another
    /// name, [`MAKE_TRIES`] times at most. A folder of that name already there is another's and
    /// fails it, untouched; nothing is left of Yuna's own when a later step fails.
    pub(super) fn make(&self, parent: &Path) -> io::Result<(PathBuf, FolderLocks)> {
        let pid = std::process::id();
        for _ in 0..MAKE_TRIES {
            let staging = parent.join(format!(
                ".{}{pid}-{}-starting",
                self.prefix,
                random_number()?
            ));
            fs::DirBuilder::new().mode(0o700).create(&staging)?;
            let folder = match lock_made_folder(&staging) {
                Ok(Some(folder)) => folder,
                // Another's sweep took it: it is that sweep's to remove.
                Ok(None) => continue,
                Err(error) => {
                    let _ = fs::remove_dir_all(&staging);
                    return Err(error);
                }
            };
            let made = self.prepare_folder(&staging).and_then(|lock| {
                let path = self.name_folder(parent, pid, &staging)?;
                Ok((
                    path,
                    FolderLocks {
                        folder,
                        _lock: lock,
                    },
                ))
            });
            if made.is_err() {
                let _ = fs::remove_dir_all(&staging);
            }
            return made;
        }
        Err(io::Error::other(format!(
            "a folder of Yuna's in {} was swept by another Yuna {MAKE_TRIES} times as it was made",
            parent.display()
        )))
    }

    /// Makes `staging`'s lock file locked, and its inner folders; returns the lock.
    fn prepare_folder(&self, staging: &Path) -> io::Result<File> {
        let lock = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(staging.join(LOCK_FILE))?;
        lock.try_lock().map_err(io::Error::from)?;
        for inner in self.inner {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(staging.join(inner))?;
        }
        Ok(lock)
    }

    /// Gives `staging` its name in `parent`, `<prefix><pid>`, never in place of another. When a
    /// folder of that name is there, a gone Yuna's whose lock is not free yet, or another user's
    /// in a shared `/tmp`, it takes `<prefix><pid>-<random>`, which no one can take before it.
    fn name_folder(&self, parent: &Path, pid: u32, staging: &Path) -> io::Result<PathBuf> {
        let prefix = self.prefix;
        let own = parent.join(format!("{prefix}{pid}"));
        match rename_without_replacing(staging, &own) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            renamed => return renamed.map(|()| own),
        }
        let other = parent.join(format!("{prefix}{pid}-{}", random_number()?));
        rename_without_replacing(staging, &other)?;
        Ok(other)
    }

    /// Whether `name` is this kind's folder's: `<prefix><pid>` or `<prefix><pid>-<n>`. A
    /// folder still being made, `.<prefix><pid>-<n>-starting`, is not.
    pub(super) fn names(&self, name: &str) -> bool {
        let Some(rest) = name.strip_prefix(self.prefix) else {
            return false;
        };
        let (pid, attempt) = rest.split_once('-').unwrap_or((rest, "0"));
        digits(pid) && digits(attempt)
    }

    /// Whether `name` is this kind's folder's while it is made: `.<prefix><pid>-<n>-starting`.
    pub(super) fn names_staging(&self, name: &str) -> bool {
        let Some(rest) = name
            .strip_prefix('.')
            .and_then(|name| name.strip_prefix(self.prefix))
            .and_then(|name| name.strip_suffix("-starting"))
        else {
            return false;
        };
        rest.split_once('-')
            .is_some_and(|(pid, random)| digits(pid) && digits(random))
    }

    /// Whether `name` is this kind's folder's for the process `pid`.
    pub(super) fn names_for(&self, name: &str, pid: u32) -> bool {
        let own = format!("{}{pid}", self.prefix);
        self.names(name)
            && name
                .strip_prefix(&own)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    }

    /// Removes each of this kind's folders in `parent`, and each still being made, that no
    /// living Yuna holds: those whose lock it can take, and whose [`LOCK_FILE`], when they have
    /// one, it can lock too. It is removed with its locks held, so that no other sweep or Yuna
    /// takes it meanwhile; never by its pid alone. A link is not followed, and a folder another
    /// user owns, in a `/tmp` every user shares, is left.
    pub(super) fn remove_stale(&self, parent: &Path) {
        let Ok(entries) = fs::read_dir(parent) else {
            return;
        };
        for entry in entries.flatten() {
            // The name first, which the directory's listing gives: `parent` may be a `/tmp` of
            // tens of thousands of entries, and reading each one's metadata cost `yuna mcp`'s
            // start 60 ms there (M2.1).
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| self.names(name) || self.names_staging(name))
            {
                remove_if_unheld(&entry.path());
            }
        }
    }
}

/// Whether `text` is a number in decimal digits.
fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Opens and locks the folder this process has just made at `path`; none when another's sweep
/// took it first, in the instant between its `mkdir` and its lock: it is gone, being removed with
/// its lock held, or removed and another folder at its path.
fn lock_made_folder(path: &Path) -> io::Result<Option<File>> {
    let folder = match open_folder(path) {
        Ok(folder) => folder,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match lock_folder(&folder) {
        Locked::Taken => {}
        Locked::Held => return Ok(None),
        Locked::Refused(error) => {
            tracing::warn!(%error, ?path, "a folder's lock is refused: its lock file alone holds it");
        }
    }
    // A sweep that took the lock first has removed it before letting it go.
    Ok(is_at(&folder, path)?.then_some(folder))
}

/// Removes the folder at `path`, a name of a Yuna's folder's, when no living Yuna holds it, with
/// its locks held: its own lock, then its [`LOCK_FILE`]'s when it has one. Where its file system
/// refuses a folder's lock, its lock file alone decides, and a folder without one is kept: nothing
/// tells whether a Yuna is making it.
fn remove_if_unheld(path: &Path) {
    // A link at the name is not followed; a folder of another user's is not Yuna's.
    let Ok(folder) = open_folder(path) else {
        return;
    };
    let user = rustix::process::geteuid().as_raw();
    if !folder
        .metadata()
        .is_ok_and(|metadata| metadata.uid() == user)
    {
        return;
    }
    let refused = match lock_folder(&folder) {
        Locked::Taken => false,
        // Its Yuna lives.
        Locked::Held => return,
        Locked::Refused(error) => {
            tracing::debug!(%error, ?path, "a folder's lock is refused: its lock file decides");
            true
        }
    };
    let lock = match open_lock_file(&folder) {
        Ok(lock) => Some(lock),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !refused => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(%error, ?path, "a Yuna's folder's lock file cannot be read");
            return;
        }
    };
    if let Some(lock) = &lock {
        match lock.try_lock() {
            Ok(()) => {}
            // A Yuna older than the folder's lock lives.
            Err(fs::TryLockError::WouldBlock) => return,
            Err(fs::TryLockError::Error(error)) => {
                tracing::warn!(%error, ?path, "a Yuna's folder's lock cannot be read");
                return;
            }
        }
    }
    // Locked, it is no other's to rename: the folder at its path is still the one locked.
    if !is_at(&folder, path).unwrap_or(false) {
        return;
    }
    match fs::remove_dir_all(path) {
        Ok(()) => tracing::info!(folder = ?path, "a folder no living Yuna holds is removed"),
        Err(error) => {
            tracing::warn!(%error, folder = ?path, "a folder no living Yuna holds cannot be removed");
        }
    }
}

/// Opens the folder at `path`, which a link at its path is not, close-on-exec.
fn open_folder(path: &Path) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = rustix::fs::open(path, flags, Mode::empty())?;
    Ok(File::from(opened))
}

/// Takes `folder`'s own lock, without waiting.
fn lock_folder(folder: &File) -> Locked {
    match folder.try_lock() {
        Ok(()) => Locked::Taken,
        Err(fs::TryLockError::WouldBlock) => Locked::Held,
        Err(fs::TryLockError::Error(error)) => Locked::Refused(error),
    }
}

/// Opens the [`LOCK_FILE`] inside `folder`, which a link there is not. Read and write: NFS
/// emulates `flock` with a byte-range lock, which an exclusive lock on a file opened read-only
/// is refused (EBADF).
fn open_lock_file(folder: &File) -> io::Result<File> {
    let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = rustix::fs::openat(folder, LOCK_FILE, flags, Mode::empty())?;
    Ok(File::from(opened))
}

/// Whether the folder at `path` is `folder` itself: not once it was removed, or another put in
/// its place.
pub(super) fn is_at(folder: &File, path: &Path) -> io::Result<bool> {
    let held = folder.metadata()?;
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(found.dev() == held.dev() && found.ino() == held.ino()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Renames `from` to `to`, refused when `to` is there.
fn rename_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(io::Error::from)
}

/// A number no other process can foresee, from the kernel's random source.
fn random_number() -> io::Result<u64> {
    let mut bytes = [0; 8];
    yuna_process::fill_random(&mut bytes)?;
    Ok(u64::from_ne_bytes(bytes))
}

/// Removes `folder`, the programs' folder, warning when a process under Yuna outlives it. A
/// folder already gone, by a panic after Yuna's stopping removed it, is no failure.
pub(super) fn remove_folder(folder: &Path) {
    if any_alive(&[]) {
        tracing::warn!("programs outlive Yuna");
    }
    remove_quietly(folder);
}

/// Removes `folder` and what it holds, warning when it cannot: one already gone is no failure.
pub(super) fn remove_quietly(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, ?folder, "a folder of Yuna's cannot be removed"),
    }
}
