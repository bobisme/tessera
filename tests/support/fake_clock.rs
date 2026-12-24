//! A preloaded wall clock that starts at a chosen time and advances by one
//! nanosecond with each reading, so that results can be compared exactly. With
//! `FAKE_MONOTONIC` it replaces the monotonic clock and sleeps as well; see
//! `tests/fixtures/time/fake-clock.c`.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub struct FakeClock {
    library: PathBuf,
    log: PathBuf,
}

impl FakeClock {
    /// Compile the library into `root`.
    pub fn new(root: &Path) -> Self {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/time/fake-clock.c");
        let library = root.join("fake-clock.so");
        let output = Command::new("cc")
            .args(["-O1", "-shared", "-fPIC", "-o"])
            .args([&library, &source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        Self {
            library,
            log: root.join("fake-clock.log"),
        }
    }

    /// Start the clock of a command at `"SECONDS NANOS"` with an empty log.
    pub fn set(&self, command: &mut Command, time: &str) {
        fs::remove_file(&self.log).ok();
        command
            .env("LD_PRELOAD", &self.library)
            .env("FAKE_WALL", time)
            .env("FAKE_LOG", &self.log);
    }

    /// `r` for each reading of the wall clock and `w` for each write to stdout,
    /// in order, since [`Self::set`]. On a faked monotonic clock also `m` for
    /// each reading, and `s` with the nanoseconds of each sleep.
    pub fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }
}
