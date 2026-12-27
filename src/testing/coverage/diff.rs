use super::{Baseline, BaselineMatch, Kind, Match, OldSite, Site, definitions, rows, spelling};
use crate::modules::{
    Definition, Module, Project, Selection, Target, parse, production_source, std_source,
};
use crate::os::OsStrExt; // For the browser build of the website.
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Git {
    root: PathBuf,
    commit: String,
    tree: BTreeMap<PathBuf, Option<String>>,
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_NO_LAZY_FETCH", "1")
        .arg("--no-replace-objects")
        .args(args)
        .output()
        .map_err(|error| format!("cannot run Git for coverage diff: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Git could not resolve coverage baseline: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

impl Git {
    fn new(dir: &Path, revision: &str) -> Result<Self, String> {
        let root = git(
            dir,
            &["rev-parse", "--path-format=absolute", "--show-toplevel"],
        )?;
        let root = PathBuf::from(OsStr::from_bytes(root.strip_suffix(b"\n").unwrap_or(&root)));
        let commit = git(
            dir,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{revision}^{{commit}}"),
            ],
        )?;
        let commit = String::from_utf8(commit)
            .map_err(|_| "invalid Git commit ID")?
            .trim()
            .to_owned();
        let listing = git(&root, &["ls-tree", "-r", "-z", "--full-tree", &commit])?;
        let mut tree = BTreeMap::new();
        for entry in listing
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or("invalid Git tree entry")?;
            let header =
                std::str::from_utf8(&entry[..tab]).map_err(|_| "invalid Git tree header")?;
            let (mode, rest) = header.split_once(' ').ok_or("invalid Git tree mode")?;
            let (kind, oid) = rest.split_once(' ').ok_or("invalid Git tree object")?;
            let file = PathBuf::from(OsStr::from_bytes(&entry[tab + 1..]));
            tree.insert(
                file,
                (kind == "blob" && matches!(mode, "100644" | "100755")).then(|| oid.to_owned()),
            );
        }
        Ok(Self { root, commit, tree })
    }

    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>, String> {
        let path = path
            .strip_prefix(&self.root)
            .map_err(|_| "source outside baseline repository")?;
        match self.tree.get(path) {
            Some(Some(oid)) => git(&self.root, &["cat-file", "blob", oid]).map(Some),
            Some(None) => Err("baseline source is not an ordinary file".into()),
            None => Ok(None),
        }
    }
}

fn header(def: &Definition) -> impl Eq + use<> {
    let signature = def
        .signature
        .iter()
        .flat_map(|fragment| spelling(&fragment.text))
        .collect::<Vec<_>>();
    let parameters = def.parameters.as_ref().map(|parameters| {
        parameters
            .iter()
            .map(|name| name.text.clone())
            .collect::<Vec<_>>()
    });
    let effects = def.effects.as_ref().map(|effects| {
        effects
            .iter()
            .flat_map(|fragment| spelling(&fragment.text))
            .collect::<Vec<_>>()
    });
    (
        def.public,
        parameters,
        signature,
        effects,
        def.type_alias.is_some(),
        def.is_hole(),
    )
}

fn imports(module: &Module) -> impl Eq + use<> {
    module
        .imports
        .iter()
        .map(|import| {
            let path = import
                .path
                .iter()
                .map(|fragment| fragment.text.clone())
                .collect::<Vec<_>>();
            let selection = match &import.selection {
                Selection::Namespace(alias) => vec![(
                    "namespace".to_owned(),
                    alias.as_ref().map(|name| name.text.clone()),
                )],
                Selection::All => vec![("all".to_owned(), None)],
                Selection::Names(names) => std::iter::once(("names".to_owned(), None))
                    .chain(names.iter().map(|name| {
                        (
                            name.name.text.clone(),
                            name.alias.as_ref().map(|alias| alias.text.clone()),
                        )
                    }))
                    .collect(),
            };
            (import.public, path, selection)
        })
        .collect::<Vec<_>>()
}

struct Previous {
    module: Option<Module>,
    same_bytes: bool,
}

fn previous(git: &Git, file: &Path, current: blake3::Hash) -> Result<Previous, String> {
    let Some(bytes) = git.read(file)? else {
        return Ok(Previous {
            module: None,
            same_bytes: false,
        });
    };
    let same_bytes = blake3::hash(&bytes) == current;
    let text = std::str::from_utf8(&bytes).map_err(|_| "baseline source is not UTF-8")?;
    let module = parse(file, &production_source(text))?;
    Ok(Previous {
        module: Some(module),
        same_bytes,
    })
}

fn targets(project: &Project) -> impl Iterator<Item = (&PathBuf, &Definition, Target)> {
    project.files.iter().flat_map(|(file, resolved)| {
        resolved.module.definitions.iter().map(move |def| {
            (
                file,
                def,
                Target {
                    module: file.clone(),
                    definition: Some(def.name.text.clone()),
                },
            )
        })
    })
}

fn changed_bindings(
    project: &Project,
    previous: &BTreeMap<PathBuf, Result<Previous, String>>,
) -> BTreeSet<Target> {
    let mut changed = BTreeSet::new();
    let mut dependents: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (file, def, target) in targets(project) {
        let resolved = &project.files[file];
        if std_source(file).is_some() {
            continue;
        }
        let same = previous
            .get(file)
            .and_then(|old| old.as_ref().ok())
            .is_some_and(|old| {
                old.module.as_ref().is_some_and(|module| {
                    imports(module) == imports(&resolved.module)
                        && definitions(module)
                            .get(def.name.text.as_str())
                            .is_some_and(|before| {
                                header(before) == header(def)
                                    && rows(before)
                                        .into_iter()
                                        .map(|row| (row.kind, row.tokens))
                                        .eq(rows(def).into_iter().map(|row| (row.kind, row.tokens)))
                            })
                })
            });
        if !same {
            changed.insert(target.clone());
        }
        for reference in &resolved.references[&def.name.text] {
            dependents
                .entry(&reference.target)
                .or_default()
                .push(target.clone());
        }
    }
    let mut drift = BTreeSet::new();
    let mut pending = changed.into_iter().collect::<Vec<_>>();
    while let Some(target) = pending.pop() {
        for caller in dependents.get(&target).into_iter().flatten() {
            if drift.insert(caller.clone()) {
                pending.push(caller.clone());
            }
        }
    }
    drift
}

pub(super) fn compare(
    project: &Project,
    sites: &mut [Site],
    revision: &str,
) -> Result<Baseline, String> {
    let root = &project.workspace.root;
    let git = Git::new(root, revision)?;
    let previous = project
        .files
        .iter()
        .filter(|(file, _)| std_source(file).is_none())
        .map(|(file, resolved)| (file.clone(), previous(&git, file, resolved.snapshot)))
        .collect::<BTreeMap<_, _>>();
    let drift = changed_bindings(project, &previous);
    let package_context_changed = project
        .workspace
        .packages
        .keys()
        .filter(|path| path.starts_with(&git.root))
        .flat_map(|path| ["tessera.toml", "tessera.lock"].map(|name| path.join(name)))
        .any(|path| match (fs::read(&path), git.read(&path)) {
            (Ok(current), Ok(Some(old))) => current != old,
            (Err(error), Ok(None)) => error.kind() != std::io::ErrorKind::NotFound,
            _ => true,
        });
    // Import/re-export edits can change which declaration the same spelling
    // resolves to. Without running the baseline resolver, treat imported
    // definitions conservatively when any relevant import list changed.
    let imports_changed = previous.iter().any(|(file, old)| {
        old.as_ref()
            .ok()
            .and_then(|old| old.module.as_ref())
            .is_some_and(|old| imports(old) != imports(&project.files[file].module))
    });
    let mut unavailable = BTreeSet::new();
    let mut removed = Vec::new();
    let mut by_definition = BTreeMap::<_, Vec<_>>::new();
    for site in sites.iter_mut() {
        by_definition
            .entry((site.file.clone(), site.definition.clone()))
            .or_default()
            .push(site);
    }
    for (file, resolved) in &project.files {
        if &resolved.package_root != root {
            continue;
        }
        let relative = file
            .strip_prefix(root)
            .map_err(|_| "source outside coverage root")?;
        let before = previous[file].as_ref();
        if before.is_err() {
            unavailable.insert(relative.to_owned());
        }
        let old_module = before.ok().and_then(|old| old.module.as_ref());
        let old = old_module.map(definitions).unwrap_or_default();
        let current = definitions(&resolved.module);
        for (name, def) in &current {
            let Some(sites) = by_definition.get_mut(&(relative.to_owned(), (*name).to_owned()))
            else {
                continue;
            };
            if before.is_err() {
                for site in sites {
                    site.baseline = Some(matching(
                        Match::Unavailable,
                        vec![],
                        true,
                        "baseline source could not be read or parsed",
                    ));
                }
                continue;
            }
            let target = Target {
                module: file.clone(),
                definition: Some((*name).to_owned()),
            };
            let before = before.unwrap();
            let changed_context = package_context_changed
                || (imports_changed && !resolved.module.imports.is_empty())
                || drift.contains(&target);
            compare_definition(
                sites,
                def,
                old.get(name).copied(),
                before.same_bytes,
                changed_context,
                &mut removed,
            );
        }
        for (name, def) in old {
            if !current.contains_key(name) {
                removed.extend(
                    rows(def)
                        .into_iter()
                        .map(|row| old_site(relative, name, row.line, row.kind)),
                );
            }
        }
    }
    // Deleted source files no longer occur in the current project's inventory.
    let package = &project.workspace.packages[root];
    if package.version.is_some() {
        let repo_root = root
            .strip_prefix(&git.root)
            .map_err(|_| "project outside Git repository")?;
        for file in git
            .tree
            .keys()
            .filter(|path| path.extension() == Some(OsStr::new("tes")))
        {
            let absolute = git.root.join(file);
            if project.files.contains_key(&absolute)
                || !(absolute.starts_with(&package.source)
                    || absolute.starts_with(root.join("tests")))
                || file
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| parent != &repo_root)
                    .any(|parent| git.tree.contains_key(&parent.join("tessera.toml")))
                || absolute.exists()
            {
                continue;
            }
            let relative = file
                .strip_prefix(repo_root)
                .map_err(|_| "source outside coverage root")?;
            match previous_file(&git, &absolute) {
                Ok(module) => removed.extend(module.definitions.iter().flat_map(|def| {
                    rows(def)
                        .into_iter()
                        .map(|row| old_site(relative, &def.name.text, row.line, row.kind))
                })),
                Err(_) => {
                    unavailable.insert(relative.to_owned());
                }
            }
        }
    }
    removed.sort_by(|a, b| (&a.file, a.line, a.kind).cmp(&(&b.file, b.line, b.kind)));
    Ok(Baseline {
        commit: git.commit,
        removed,
        unavailable_files: unavailable.into_iter().collect(),
    })
}

fn previous_file(git: &Git, file: &Path) -> Result<Module, String> {
    previous(git, file, blake3::Hash::from_bytes([0; 32]))?
        .module
        .ok_or_else(|| "missing baseline file".into())
}

fn matching(
    status: Match,
    lines: Vec<usize>,
    changed: bool,
    reason: &'static str,
) -> BaselineMatch {
    BaselineMatch {
        status,
        lines,
        changed,
        reason,
    }
}

fn old_site(file: &Path, definition: &str, line: usize, kind: Kind) -> OldSite {
    OldSite {
        file: file.to_owned(),
        definition: definition.to_owned(),
        line,
        kind,
    }
}

fn compare_definition(
    sites: &mut [&mut Site],
    current: &Definition,
    previous: Option<&Definition>,
    same_bytes: bool,
    changed_context: bool,
    removed: &mut Vec<OldSite>,
) {
    let Some(previous) =
        previous.filter(|prev| prev.type_alias.is_some() == current.type_alias.is_some())
    else {
        for site in sites {
            site.baseline = Some(matching(
                Match::Unmatched,
                vec![],
                true,
                "definition is absent in baseline",
            ));
        }
        return;
    };
    let old = rows(previous);
    let new = rows(current);
    let old_keys = old
        .iter()
        .map(|row| (row.kind, row.tokens.as_slice()))
        .collect::<Vec<_>>();
    let new_keys = new
        .iter()
        .map(|row| (row.kind, row.tokens.as_slice()))
        .collect::<Vec<_>>();
    let same_layout = old_keys == new_keys;
    let changed_context = changed_context || header(previous) != header(current);
    let positions = |keys: &[_]| {
        let mut result = BTreeMap::<_, Vec<usize>>::new();
        for (i, &key) in keys.iter().enumerate() {
            result.entry(key).or_default().push(i);
        }
        result
    };
    let old_positions = positions(&old_keys);
    let new_positions = positions(&new_keys);
    let mut in_order = BTreeSet::new();
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &old_keys, &new_keys) {
        if let similar::DiffOp::Equal { new_index, len, .. } = op {
            in_order.extend(new_index..new_index + len);
        }
    }
    for ((site, key), index) in sites.iter_mut().zip(&new_keys).zip(0..) {
        let candidates = old_positions
            .get(key)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let lines = || candidates.iter().map(|&index| old[index].line).collect();
        let result = if same_layout && !changed_context {
            let status = if same_bytes {
                Match::Exact
            } else {
                Match::Structural
            };
            matching(
                status,
                vec![old[index].line],
                false,
                "same source role and token order",
            )
        } else if candidates.is_empty() {
            matching(
                Match::Unmatched,
                vec![],
                true,
                "no baseline row with the same role and tokens",
            )
        } else if !same_layout && (candidates.len() != 1 || new_positions[key].len() != 1) {
            matching(
                Match::Ambiguous,
                lines(),
                true,
                "repeated source rows after an edit",
            )
        } else if changed_context || !in_order.contains(&index) {
            matching(
                Match::Candidate,
                lines(),
                true,
                "definition context, dependency or source order changed",
            )
        } else {
            matching(
                Match::Structural,
                lines(),
                false,
                "unique ordered source row",
            )
        };
        site.baseline = Some(result);
    }
    if let Some(site) = sites.first() {
        removed.extend(
            old.iter()
                .zip(&old_keys)
                .filter(|(_, key)| !new_positions.contains_key(key))
                .map(|(row, _)| old_site(&site.file, &site.definition, row.line, row.kind)),
        );
    }
}
