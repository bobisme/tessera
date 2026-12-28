//! What `check` calls certain, against real runs: a function whose every call is
//! said to stop the program must never give a value (bn-1nc8n).
use super::{Outcome, Program, Tools, path, print};
use std::path::Path;

/// The functions under test that `check` says always fail.
pub struct Claims {
    names: Vec<String>,
    /// `check` refuses the whole program.
    all: bool,
}

impl Claims {
    pub fn of(tools: &Tools, source: &Path) -> Self {
        let args = ["check", path(source), "--no-lean"];
        let said = tools.call(&tools.tessera, &args, "", false).stderr;
        let named = |line: &str| {
            let (_, rest) = line.split_once(": note: every call of ")?;
            let (name, _) = rest.split_once(" stops the program here: ")?;
            Some(name.to_owned())
        };
        Self {
            names: said.lines().filter_map(named).collect(),
            all: said.lines().any(|line| {
                line.contains(": this always stops the program: ") && !line.contains(": note: ")
            }),
        }
    }

    /// Whether `check` claims that the function with this number fails.
    pub fn holds(&self, program: &Program, test: usize) -> bool {
        self.all || self.names.contains(&program.tests[test].name)
    }

    /// The report of a run that ended well against a claim.
    pub fn broken(&self, seed: u64, program: &Program, test: usize, run: &Outcome) -> String {
        let small = program.only(vec![program.tests[test].clone()]);
        let (source, _) = print(&small);
        format!(
            "CERTAIN to fail, seed {seed} {}, but it gave {}\n{source}",
            program.tests[test].name, run.stdout
        )
    }
}
