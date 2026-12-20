//! Owner-local snapshots. A directory lock serializes admission and publication;
//! an independently locked reservation charges the full artifact budget during a run.

use rustix::{
    fs::{
        AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, Stat, fchmod, flock, fstat, open,
        openat, renameat, statat, unlinkat,
    },
    io::Errno,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tessera::observe::events::{MAX_BYTES, Recording};

const QUOTA: u64 = 256 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const ARTIFACT: u64 = MAX_BYTES as u64;
const PREFIX: &str = "tessera-history-";
const EMPTY: &str = "no retained trace; opt in with run --trace-history";
const UNAVAILABLE: &str = "trace history is unavailable or not private";
const BUSY: &str = "trace history is busy; retry";
const FILE_FLAGS: OFlags = OFlags::NOFOLLOW
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
const LOCK: &str = ".lock";

enum Entry {
    Closed(u64),
    Active,
}

impl Entry {
    fn parse(name: &str) -> Option<Self> {
        let (key, suffix) = name.strip_prefix(PREFIX)?.split_once('.')?;
        if !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        match (key.len(), suffix) {
            (16, "json") => u64::from_str_radix(key, 16).ok().map(Self::Closed),
            (32, "active") => Some(Self::Active),
            _ => None,
        }
    }
}

pub(super) fn is_managed_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().and_then(Entry::parse).is_some()
}

fn location() -> Result<PathBuf, &'static str> {
    let absolute_env = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute_env("XDG_STATE_HOME")
        .or_else(|| absolute_env("HOME").map(|home| home.join(".local/state")))
        .ok_or("trace history needs an absolute XDG_STATE_HOME or HOME")?;
    Ok(base.join("tessera/trace-history"))
}

struct Store(fs::File);

impl Store {
    fn open(path: &Path, create: bool) -> Result<Self, &'static str> {
        use std::os::unix::fs::DirBuilderExt;

        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)
                .map_err(|_| UNAVAILABLE)?;
        }
        let fd = open(
            path,
            FILE_FLAGS | OFlags::RDONLY | OFlags::DIRECTORY,
            Mode::empty(),
        )
        .map_err(|error| {
            if error == Errno::NOENT && !create {
                EMPTY
            } else {
                UNAVAILABLE
            }
        })?;
        let store = Self(fd.into());
        store.check_directory()?;
        Ok(store)
    }

    fn check_directory(&self) -> Result<(), &'static str> {
        let meta = self.0.metadata().map_err(|_| UNAVAILABLE)?;
        if !super::owner_only(&meta) {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    fn lock(&self) -> Result<fs::File, &'static str> {
        self.check_directory()?;
        let flags = FILE_FLAGS | OFlags::RDWR;
        let fd = match openat(
            &self.0,
            LOCK,
            flags | OFlags::CREATE | OFlags::EXCL,
            PRIVATE_FILE,
        ) {
            Ok(fd) => fd,
            Err(Errno::EXIST) => {
                openat(&self.0, LOCK, flags, Mode::empty()).map_err(|_| UNAVAILABLE)?
            }
            Err(_) => return Err(UNAVAILABLE),
        };
        check_file(&fstat(&fd).map_err(|_| UNAVAILABLE)?)?;
        flock(&fd, FlockOperation::NonBlockingLockExclusive).map_err(|error| {
            if error == Errno::WOULDBLOCK {
                BUSY
            } else {
                UNAVAILABLE
            }
        })?;
        Ok(fd.into())
    }

    // Call only under the directory lock. Readers inspect metadata, not the
    // contents of every retained artifact.
    fn scan(&self) -> Result<Inventory, &'static str> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| UNAVAILABLE)?;
        let mut inventory = Inventory {
            bytes: 0,
            closed: Vec::new(),
        };
        for entry in Dir::read_from(&self.0).map_err(|_| UNAVAILABLE)? {
            let entry = entry.map_err(|_| UNAVAILABLE)?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let Some(kind) = Entry::parse(name) else {
                continue;
            };
            let stat = match statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                // An aborted writer can release its reservation between iterations.
                Err(Errno::NOENT) => continue,
                Err(_) => return Err(UNAVAILABLE),
            };
            check_file(&stat)?;
            match kind {
                Entry::Closed(sequence) if !expired(&stat, now) => {
                    let size = stat.st_size as u64;
                    inventory.bytes = inventory.bytes.saturating_add(size);
                    inventory.closed.push(Closed {
                        sequence,
                        name: name.to_owned(),
                        size,
                    });
                }
                Entry::Closed(_) => self.remove(name)?,
                Entry::Active => {
                    let file = match openat(&self.0, name, FILE_FLAGS | OFlags::RDWR, Mode::empty())
                    {
                        Ok(file) => file,
                        Err(Errno::NOENT) => continue,
                        Err(_) => return Err(UNAVAILABLE),
                    };
                    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                        Ok(()) => self.remove(name)?,
                        Err(Errno::WOULDBLOCK) => {
                            inventory.bytes = inventory.bytes.saturating_add(ARTIFACT);
                        }
                        Err(_) => return Err(UNAVAILABLE),
                    }
                }
            }
        }
        inventory
            .closed
            .sort_unstable_by_key(|entry| entry.sequence);
        Ok(inventory)
    }

    fn remove(&self, name: &str) -> Result<(), &'static str> {
        match unlinkat(&self.0, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(_) => Err(UNAVAILABLE),
        }
    }
}

fn check_file(stat: &Stat) -> Result<(), &'static str> {
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != rustix::process::geteuid().as_raw()
        || stat.st_mode & 0o077 != 0
        || stat.st_nlink != 1
    {
        return Err(UNAVAILABLE);
    }
    if stat.st_size as u64 > ARTIFACT {
        return Err("managed trace exceeds artifact byte budget");
    }
    Ok(())
}

fn expired(stat: &Stat, now: Duration) -> bool {
    let Ok(seconds) = u64::try_from(stat.st_mtime) else {
        return true;
    };
    let modified = Duration::new(seconds, stat.st_mtime_nsec as u32);
    // A future timestamp cannot establish a still-valid age.
    now.checked_sub(modified).is_none_or(|age| age >= MAX_AGE)
}

struct Closed {
    sequence: u64,
    name: String,
    size: u64,
}

struct Inventory {
    bytes: u64,
    closed: Vec<Closed>,
}

impl Inventory {
    fn make_room(&mut self, store: &Store, additional: u64) -> Result<(), &'static str> {
        let mut evicted = 0;
        for entry in &self.closed {
            if self.bytes <= QUOTA - additional {
                break;
            }
            store.remove(&entry.name)?;
            self.bytes -= entry.size;
            evicted += 1;
        }
        self.closed.drain(..evicted);
        if self.bytes > QUOTA - additional {
            return Err("trace history quota exhausted by active runs");
        }
        Ok(())
    }
}

pub(super) struct Reservation {
    store: Store,
    name: String,
    file: fs::File,
    started: Instant,
}

pub(super) fn reserve() -> Result<Reservation, &'static str> {
    let store = Store::open(&location()?, true)?;
    let _lock = store.lock()?;
    store.scan()?.make_room(&store, ARTIFACT)?;
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| UNAVAILABLE)?;
    let nonce = u128::from_ne_bytes(random);
    let name = format!("{PREFIX}{nonce:032x}.active");
    let fd = openat(
        &store.0,
        name.as_str(),
        FILE_FLAGS | OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
        PRIVATE_FILE,
    )
    .map_err(|_| UNAVAILABLE)?;
    let reservation = Reservation {
        store,
        name,
        file: fd.into(),
        started: Instant::now(),
    };
    fchmod(&reservation.file, PRIVATE_FILE).map_err(|_| UNAVAILABLE)?;
    flock(&reservation.file, FlockOperation::NonBlockingLockExclusive).map_err(|_| UNAVAILABLE)?;
    Ok(reservation)
}

impl Reservation {
    pub(super) fn publish(mut self, recording: &Recording) -> Result<(), &'static str> {
        super::write_snapshot(&mut self.file, recording)
            .map_err(|_| "cannot write trace history")?;
        let _lock = self.store.lock()?;
        let inventory = self.store.scan()?;
        if self.started.elapsed() >= MAX_AGE {
            return Err("trace history reservation expired before publication");
        }
        let last = inventory.closed.last().map_or(0, |entry| entry.sequence);
        let sequence = last
            .checked_add(1)
            .ok_or("trace history sequence exhausted")?;
        let name = format!("{PREFIX}{sequence:016x}.json");
        // This name is not in the inventory. Only the directory lock holder
        // can publish, and it never opens a published snapshot for writing.
        renameat(
            &self.store.0,
            self.name.as_str(),
            &self.store.0,
            name.as_str(),
        )
        .map_err(|_| "cannot publish trace history")?;
        self.name.clear();
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.name.is_empty()
            && let Ok(_lock) = self.store.lock()
        {
            let _ = self.store.remove(&self.name);
        }
    }
}

pub(super) fn read_last() -> Result<Vec<u8>, &'static str> {
    let store = Store::open(&location()?, false)?;
    let lock = store.lock()?;
    let mut inventory = store.scan()?;
    inventory.make_room(&store, 0)?;
    let latest = inventory.closed.last().ok_or(EMPTY)?;
    let file = openat(
        &store.0,
        latest.name.as_str(),
        FILE_FLAGS | OFlags::RDONLY,
        Mode::empty(),
    )
    .map_err(|_| UNAVAILABLE)?;
    let stat = fstat(&file).map_err(|_| UNAVAILABLE)?;
    check_file(&stat)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| UNAVAILABLE)?;
    if expired(&stat, now) {
        store.remove(&latest.name)?;
        return Err(EMPTY);
    }
    drop(lock);
    super::read_private_file(file.into())
}
