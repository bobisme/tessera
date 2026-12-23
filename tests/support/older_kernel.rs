//! Runs a program as on Linux before 7.2, whose `openat2` cannot refuse
//! special files itself. On such a kernel it changes nothing.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

pub struct OlderKernel(PathBuf);

impl OlderKernel {
    /// Compile the wrapper into `root`.
    pub fn new(root: &Path) -> Self {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/files/older-kernel.c");
        let wrapper = root.join("older-kernel");
        let output = Command::new("cc")
            .args(["-O1", "-o"])
            .args([&wrapper, &source])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        Self(wrapper)
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(&self.0);
        command.arg(program);
        command
    }

    /// Rename `one` to `other`, or exchange them, just before a call of
    /// `openat2`, counted from 1.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn moving(
        &self,
        call: usize,
        one: &Path,
        other: &Path,
        program: impl AsRef<OsStr>,
    ) -> Command {
        let mut command = Command::new(&self.0);
        command.arg("--move").arg(call.to_string());
        command.args([one, other]).arg(program);
        command
    }

    /// With another answer: `--none` is Linux before 5.6, without `openat2`.
    #[allow(dead_code)] // Not every test binary uses it.
    pub fn answering(&self, answer: &str, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(&self.0);
        command.arg(answer).arg(program);
        command
    }
}
