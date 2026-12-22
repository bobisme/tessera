//! Turn the inputs that mutation testing found into tests, for review.
use super::{MutationReport, MutationResult, MutationStatus, Status, relative_message};
use crate::modules::{NativeSuite, Project, TestDeclarationId};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Tests to add, checked against the current source but not yet written.
#[derive(Default)]
pub struct MissingTests {
    /// The source that each file had and will have.
    files: BTreeMap<PathBuf, (String, String)>,
    /// The file and name of each test.
    pub added: Vec<(PathBuf, String)>,
    /// Changes that an added test catches.
    pub caught: usize,
    /// Changes with an input that could not become a test, and why.
    pub skipped: Vec<String>,
}

struct Proposal<'a> {
    file: &'a Path,
    function: &'a str,
    assertion: &'a str,
    changes: Vec<&'a MutationResult>,
}

fn place(change: &MutationResult) -> String {
    let site = &change.site;
    format!("{}:{}:{}", site.file.display(), site.line, site.start + 1)
}

impl NativeSuite {
    /// Write a test for each difference in `report`, and check it: it must
    /// pass now and fail with the change that it is for.
    pub fn missing_tests(
        &self,
        path: &Path,
        report: &MutationReport,
    ) -> Result<MissingTests, String> {
        let mut missing = MissingTests::default();
        let mut proposals: Vec<Proposal> = vec![];
        for change in &report.mutants {
            let Some(found) = change.search.as_ref().and_then(|s| s.difference.as_ref()) else {
                continue;
            };
            let Some(assertion) = &found.test else {
                missing.skipped.push(format!(
                    "{}: the input or answer of {} has no literal",
                    place(change),
                    found.function
                ));
                continue;
            };
            match proposals.iter_mut().find(|p| p.assertion == assertion) {
                Some(proposal) => proposal.changes.push(change),
                None => proposals.push(Proposal {
                    file: &found.file,
                    function: &found.function,
                    assertion,
                    changes: vec![change],
                }),
            }
        }
        for proposal in &proposals {
            let file = proposal.file;
            if !missing.files.contains_key(file) {
                let source =
                    fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
                if blake3::hash(source.as_bytes()) != self.project.files[file].snapshot {
                    return Err(changed(file));
                }
                missing.files.insert(file.into(), (source.clone(), source));
            }
            let name = self.unused_name(&missing, proposal);
            match self.check(path, &missing, proposal, &name) {
                Ok(source) => {
                    missing.files.get_mut(file).expect("read file").1 = source;
                    missing.caught += proposal.changes.len();
                    missing.added.push((file.into(), name));
                }
                Err(reason) => missing.skipped.extend(
                    proposal
                        .changes
                        .iter()
                        .map(|change| format!("{}: {reason}", place(change))),
                ),
            }
        }
        Ok(missing)
    }

    fn unused_name(&self, missing: &MissingTests, proposal: &Proposal) -> String {
        let used: BTreeSet<&str> = self.project.files[proposal.file]
            .module
            .tests
            .iter()
            .filter_map(|test| match &test.id {
                TestDeclarationId::Test(name) | TestDeclarationId::Property(name) => {
                    Some(name.as_str())
                }
                _ => None,
            })
            .chain(missing.added.iter().map(|(_, name)| name.as_str()))
            .collect();
        (1..)
            .map(|i| format!("{} case {i}", proposal.function))
            .find(|name| !used.contains(name.as_str()))
            .expect("an unused number")
    }

    /// The new source of the file, if the test does its job.
    fn check(
        &self,
        path: &Path,
        missing: &MissingTests,
        proposal: &Proposal,
        name: &str,
    ) -> Result<String, String> {
        let root = &self.project.workspace.root;
        let source = with_test(&missing.files[proposal.file].1, proposal, name);
        let overlays = missing
            .files
            .iter()
            .map(|(file, (_, new))| (file.clone(), new.clone()))
            .chain([(proposal.file.into(), source.clone())])
            .collect();
        let mut suite = Project::tests_from_overlays(path, overlays)
            .map_err(|error| relative_message(&error, root))?;
        suite.cases.retain(|case| {
            case.file == proposal.file
                && matches!(&case.id.declaration, TestDeclarationId::Test(test) if test == name)
        });
        let report = suite.run_seeded(0);
        let [case] = report.cases.as_slice() else {
            return Err("the new test was not found".into());
        };
        if case.status != Status::Passed {
            let failure = case.failure.as_ref().map(|failure| failure.message.clone());
            return Err(format!(
                "`{}` does not pass as written: {}",
                proposal.assertion,
                failure.or(case.detail.clone()).unwrap_or_default()
            ));
        }
        let mutated = suite.mutations(false)?;
        for change in &proposal.changes {
            let noticed = mutated.mutants.iter().any(|mutant| {
                mutant.site == change.site
                    && matches!(
                        mutant.status,
                        MutationStatus::Killed | MutationStatus::TimedOut
                    )
            });
            if !noticed {
                return Err(format!(
                    "`{}` does not notice the change",
                    proposal.assertion
                ));
            }
        }
        Ok(source)
    }
}

fn changed(file: &Path) -> String {
    format!(
        "{}: the file changed while its tests ran; nothing was written",
        file.display()
    )
}

/// The assertion holds what the code does now, which may be wrong.
fn with_test(source: &str, proposal: &Proposal, name: &str) -> String {
    let mut changes: Vec<_> = proposal
        .changes
        .iter()
        .map(|change| {
            format!(
                "`{}` instead of `{}` on line {}",
                change.new_symbol, change.old_symbol, change.site.line
            )
        })
        .collect();
    changes.dedup();
    let test = format!(
        "\n# Unreviewed: no other test notices {}.\n# This is the answer now. If it is right, delete this comment.\ntest \"{name}\"\n  {}\n",
        changes.join(", or "),
        proposal.assertion
    );
    let mut source = source.to_owned();
    let windows = source.contains("\r\n");
    if !source.ends_with('\n') {
        source.push_str(if windows { "\r\n" } else { "\n" });
    }
    source.push_str(&if windows {
        test.replace('\n', "\r\n")
    } else {
        test
    });
    source
}

impl MissingTests {
    /// Add the tests, unless a file changed since it was read.
    pub fn write(&self) -> Result<(), String> {
        let mut staged = vec![];
        for (file, (old, new)) in &self.files {
            if old == new {
                continue;
            }
            let io = |e: std::io::Error| format!("{}: {e}", file.display());
            let mut temp =
                tempfile::NamedTempFile::new_in(file.parent().ok_or("missing source directory")?)
                    .map_err(io)?;
            temp.write_all(new.as_bytes()).map_err(io)?;
            temp.as_file()
                .set_permissions(fs::metadata(file).map_err(io)?.permissions())
                .map_err(io)?;
            temp.as_file().sync_all().map_err(io)?;
            staged.push((file, old, temp));
        }
        for (file, old, _) in &staged {
            if fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))? != **old {
                return Err(changed(file));
            }
        }
        for (file, _, temp) in staged {
            temp.persist(file)
                .map_err(|e| format!("{}: {}", file.display(), e.error))?;
        }
        Ok(())
    }
}
