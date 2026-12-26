//! One program in `tessera run` and in a packaged build of each backend.
#![allow(dead_code)] // Each test file uses a part of this.
use crate::packaged::{self, Packaged, Program, limited, text};
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

/// A program for `tessera run` and in each native build.
pub struct Engines {
    pub source: PathBuf,
    pub builds: Vec<(&'static str, PathBuf)>,
}

impl Engines {
    pub fn new(packaged: &Packaged, name: &str, source: &str) -> Self {
        let mut program = packaged.program(name, source);
        program.effects = true;
        Self::build(packaged, &program)
    }

    pub fn build(packaged: &Packaged, program: &Program) -> Self {
        let build = |backend| {
            let (built, binary) = packaged.build(program, backend);
            assert!(built.status.success(), "{backend}: {built:?}");
            (backend, binary)
        };
        Self {
            builds: packaged::backends().into_iter().map(build).collect(),
            source: program.source.clone(),
        }
    }

    /// The commands without their input and flags, that of `run` first.
    pub fn commands(&self) -> Vec<(&'static str, Command)> {
        let mut run = limited(Path::new(TESSERA));
        run.arg("run").arg(&self.source);
        let builds = self.builds.iter();
        let builds = builds.map(|(backend, binary)| (*backend, limited(binary)));
        [("run", run)].into_iter().chain(builds).collect()
    }

    /// Compare what each engine does with this input. Return what `run` did.
    pub fn compare(&self, args: &[&str], input: &[u8]) -> Output {
        self.compare_on(args, |command| {
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // A program that refuses its launch does not read this.
            let _ = child.stdin.take().unwrap().write_all(input);
            child.wait_with_output().unwrap()
        })
    }

    pub fn compare_on(&self, args: &[&str], call: impl Fn(&mut Command) -> Output) -> Output {
        let mut expected: Option<Output> = None;
        for (engine, mut command) in self.commands() {
            command.args(args).env("CUDA_VISIBLE_DEVICES", "");
            let seen = call(&mut command);
            let Some(expected) = &expected else {
                expected = Some(seen);
                continue;
            };
            let at = format!("{:?} {engine} {args:?}", self.source);
            assert_eq!(text(&seen.stdout), text(&expected.stdout), "{at}: {seen:?}");
            assert_eq!(text(&seen.stderr), text(&expected.stderr), "{at}");
            assert_eq!(seen.status, expected.status, "{at}");
        }
        expected.unwrap()
    }
}
