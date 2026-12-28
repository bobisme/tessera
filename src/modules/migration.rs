//! Stage an edition migration in resolver overlays and emit a read-only patch.
use super::{
    NativeSuite, Project, Workspace, api_diff, doc_tests, package::MANIFEST, renames, stdlib,
    supported_edition,
};
use crate::language::Language;
use similar::TextDiff;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

pub struct Migration {
    input: PathBuf,
    snapshot: String,
    patch: String,
    files: usize,
    candidate: NativeSuite,
}

pub struct Validation {
    pub files: usize,
    pub tests: usize,
    pub examples: usize,
    pub illustrations: usize,
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Sources of the selected package that use names which this toolchain replaced:
/// the text on disk and the text with the new names.
fn renamed(dir: &Path, found: &mut BTreeMap<PathBuf, (String, String)>) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{}: {e}", dir.display());
    for entry in fs::read_dir(dir).map_err(error)? {
        let entry = entry.map_err(error)?;
        let (path, kind) = (entry.path(), entry.file_type().map_err(error)?);
        if kind.is_dir() && !path.join(MANIFEST).exists() {
            renamed(&path, found)?;
        } else if kind.is_file() && path.extension().is_some_and(|x| x == "tes") {
            rename(&path, found)?;
        }
    }
    Ok(())
}

fn rename(path: &Path, found: &mut BTreeMap<PathBuf, (String, String)>) -> Result<(), String> {
    let before = read(path)?;
    let after = renames::rewrite(path, &before);
    if before != after {
        found.insert(path.to_owned(), (before, after));
    }
    Ok(())
}

struct Inputs {
    suite: NativeSuite,
    snapshot: String,
    manifest: Option<String>,
    renamed: BTreeMap<PathBuf, (String, String)>,
}

fn inputs(input: &Path) -> Result<Inputs, String> {
    let workspace = Workspace::discover_for_migration(input)?;
    let root = &workspace.root;
    let package = &workspace.packages[root];
    let manifest = if package.version.is_some() {
        if input != root && input != root.join(MANIFEST) {
            return Err(
                "select a package directory or tessera.toml to migrate the entire package".into(),
            );
        }
        let path = root.join(MANIFEST);
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink())
            || package.source != root.join("src")
        {
            return Err("migration requires a regular tessera.toml and src directory".into());
        }
        Some(read(&path)?)
    } else {
        None
    };
    let mut found = BTreeMap::new();
    if manifest.is_some() {
        for dir in [root.join("src"), root.join("tests")] {
            if dir.is_dir() && !dir.is_symlink() {
                renamed(&dir, &mut found)?;
            }
        }
    } else {
        rename(&workspace.entry, &mut found)?;
    }
    let overlays = found
        .iter()
        .map(|(path, (_, after))| (path.clone(), after.clone()))
        .collect();
    let suite = Project::tests_in_workspace(workspace, overlays, true)?;
    let project = &suite.project;
    let root = &project.workspace.root;
    let mut hash = blake3::Hasher::new_derive_key("tessera migration snapshot v1");
    let mut part = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    part(project.doc_snapshot(&project.workspace.entry).as_bytes());
    for (before, _) in found.values() {
        part(before.as_bytes());
    }
    let (roots, _) = project.package_order();
    for package in roots {
        if package == root {
            part(manifest.as_deref().unwrap_or_default().as_bytes());
        } else {
            part(read(&package.join(MANIFEST))?.as_bytes());
        }
    }
    if manifest.is_some() {
        let lock = root.join("tessera.lock");
        match fs::read(&lock) {
            Ok(bytes) => {
                part(b"lock");
                part(&bytes);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => part(b"no lock"),
            Err(e) => return Err(format!("{}: {e}", lock.display())),
        }
    }
    Ok(Inputs {
        snapshot: hash.finalize().to_hex().to_string(),
        suite,
        manifest,
        renamed: found,
    })
}

fn manifest_edit(before: &str, edition: &str) -> Result<String, String> {
    let mut expected: toml::Value = toml::from_str(before).map_err(|e| e.to_string())?;
    let package = expected["package"]
        .as_table_mut()
        .ok_or("missing package table")?;
    if package.get("edition").and_then(toml::Value::as_str) == Some(edition) {
        return Ok(before.to_owned());
    }
    package.insert("edition".into(), toml::Value::String(edition.into()));
    let mut document: toml_edit::DocumentMut = before
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    document["package"]["edition"] = toml_edit::value(edition);
    let after = document.to_string();
    if toml::from_str::<toml::Value>(&after).map_err(|e| e.to_string())? != expected {
        return Err("ambiguous manifest edit: the candidate changes more than the edition".into());
    }
    Ok(after)
}

fn append_diff(
    patch: &mut String,
    path: &Path,
    before: &str,
    after: &str,
) -> Result<usize, String> {
    if before == after {
        return Ok(0);
    }
    let path = path
        .to_str()
        .filter(|p| !p.contains(|c: char| c.is_control() || matches!(c, '\\' | '"')))
        .ok_or_else(|| format!("cannot represent {path:?} in an unambiguous patch"))?;
    if before.contains('\0') || after.contains('\0') {
        return Err(format!(
            "{path}: cannot generate a text patch containing NUL"
        ));
    }
    // The diff library treats a bare CR as a newline; patch readers do not.
    if [before, after].iter().any(|text| {
        text.match_indices('\r')
            .any(|(i, _)| text.as_bytes().get(i + 1) != Some(&b'\n'))
    }) {
        return Err(format!("{path}: cannot generate a text patch with bare CR"));
    }
    let diff = TextDiff::from_lines(before, after);
    patch.push_str(
        &diff
            .unified_diff()
            .header(&format!("a/{path}"), &format!("b/{path}"))
            .to_string(),
    );
    Ok(1)
}

impl Migration {
    pub fn prepare(path: &Path, edition: &str) -> Result<Self, String> {
        let edition = supported_edition(edition)?;
        if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
            return Err("select the original package or source rather than a symlink".into());
        }
        let input = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let Inputs {
            suite: mut original,
            snapshot,
            manifest,
            renamed,
        } = inputs(&input)?;
        let project = &mut original.project;
        let root = &project.workspace.root;
        let package = &project.workspace.packages[root];
        let from = &package.edition;
        if from != edition {
            return Err(format!("no migration rule for edition {from} -> {edition}"));
        }
        let mut patch = format!(
            "Tessera edition migration: {from} -> {edition}\nToolchain: {}\nSnapshot: {snapshot}\n\n",
            doc_tests::TOOLCHAIN
        );
        let mut files = 0;
        let mut overlays = BTreeMap::new();
        for (file, before) in project.loaded_sources.take().unwrap() {
            if stdlib::is_root(&project.files[&file].package_root) {
                continue;
            }
            let selected = project.files[&file].package_root == *root
                && (package.version.is_some() || file == project.workspace.entry);
            let after = if selected {
                let relative = file.strip_prefix(root).map_err(|e| e.to_string())?;
                let formatted = crate::format::format(
                    &before,
                    Language::of(project.files[&file].module.edition),
                )
                .map_err(|e| format!("{}: {e}", relative.display()))?;
                let written = renamed.get(&file).map_or(&before, |(before, _)| before);
                files += append_diff(&mut patch, relative, written, &formatted)?;
                formatted
            } else {
                before
            };
            overlays.insert(file, after);
        }
        if let Some(before) = manifest {
            let after = manifest_edit(&before, edition)?;
            files += append_diff(&mut patch, Path::new(MANIFEST), &before, &after)?;
        }

        let entry = project.workspace.entry.clone();
        let entries: BTreeSet<_> = [
            Some(entry.clone()),
            package.library.clone(),
            package.main.clone(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut workspace = project.workspace.clone();
        workspace.packages.get_mut(root).unwrap().edition = edition.into();
        let mut candidate = Project::tests_in_workspace(workspace, overlays, false)
            .map_err(|e| format!("candidate does not resolve: {e}"))?;
        if !project.files.keys().eq(candidate.project.files.keys()) {
            return Err("ambiguous migration: resolved module inventory changed".into());
        }
        for (file, before) in &project.files {
            let after = &candidate.project.files[file];
            if !before
                .bindings
                .iter()
                .map(|(name, binding)| (name, &binding.target, binding.public))
                .eq(after
                    .bindings
                    .iter()
                    .map(|(name, binding)| (name, &binding.target, binding.public)))
                || !before
                    .references
                    .iter()
                    .map(|(name, refs)| (name, refs.iter().map(|r| &r.target).collect::<Vec<_>>()))
                    .eq(after.references.iter().map(|(name, refs)| {
                        (name, refs.iter().map(|r| &r.target).collect::<Vec<_>>())
                    }))
            {
                return Err(format!(
                    "{}: ambiguous migration: resolved names or references changed",
                    file.display()
                ));
            }
        }
        for api_entry in entries {
            project.workspace.entry.clone_from(&api_entry);
            candidate.project.workspace.entry = api_entry;
            let review = api_diff::compare(project, &candidate.project, None)?;
            if let Some(change) = review.changes.first() {
                return Err(format!(
                    "ambiguous migration: {} resolved interface change(s), including {} ({})",
                    review.changes.len(),
                    change.name,
                    change.aspect
                ));
            }
        }
        candidate.project.workspace.entry = entry;
        if !original
            .cases
            .iter()
            .map(|case| (&case.id, &case.target))
            .eq(candidate.cases.iter().map(|case| (&case.id, &case.target)))
        {
            return Err("ambiguous migration: native test identities or targets changed".into());
        }
        Ok(Self {
            input,
            snapshot,
            patch,
            files,
            candidate,
        })
    }

    /// A saved patch must match the full candidate, including its provenance.
    pub fn verify_patch(&self, saved: &str) -> Result<(), String> {
        if saved != self.patch {
            return Err("stale or modified migration patch; regenerate it before applying".into());
        }
        Ok(())
    }

    pub fn validate(
        mut self,
        check: impl FnOnce(&Project) -> Result<(), String>,
    ) -> Result<(String, Validation), String> {
        let project = &mut self.candidate.project;
        let entry = project.workspace.entry.clone();
        if let Some(lib) = &project.workspace.packages[&project.workspace.root].library {
            project.workspace.entry.clone_from(lib);
        }
        let docs = project.run_doc_tests();
        project.workspace.entry = entry;
        if docs.failed != 0 {
            let failures = docs
                .cases
                .iter()
                .filter(|case| {
                    !matches!(
                        case.result,
                        doc_tests::ResultKind::Passed
                            | doc_tests::ResultKind::Illustration
                            | doc_tests::ResultKind::ExpectedDiagnostic { .. }
                    )
                })
                .map(|case| {
                    format!(
                        "{}:{}: {:?}",
                        case.fence.module.display(),
                        case.line,
                        case.result
                    )
                })
                .collect::<Vec<_>>();
            return Err(format!(
                "documentation examples failed:\n{}",
                failures.join("\n")
            ));
        }
        let tests = self.candidate.run();
        if tests.passed != tests.cases.len() {
            let mut message = String::from("native tests did not all pass:");
            for case in tests
                .cases
                .iter()
                .filter(|case| case.status != crate::testing::Status::Passed)
            {
                let _ = write!(
                    message,
                    "\n  {:?}: {:?}: {:?}",
                    case.id, case.status, case.detail
                );
            }
            return Err(message);
        }
        check(&self.candidate.project)?;
        let current = inputs(&self.input)
            .map_err(|e| format!("migration inputs became stale during validation: {e}"))?;
        if self.snapshot != current.snapshot {
            return Err(
                "migration inputs became stale during validation; regenerate the patch".into(),
            );
        }
        Ok((
            self.patch,
            Validation {
                files: self.files,
                tests: tests.passed,
                examples: docs.passed,
                illustrations: docs.illustrations,
            },
        ))
    }
}
