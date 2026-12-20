use super::{Entry, Fragment, Project, Site, Target, words};
use crate::composite::scalars::{Nominal, patterns::CaseDelta};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
};

// Pair nominal types across snapshots by their declaration location in the
// package graph, rather than comparing process-local absolute paths or hashes.
pub(super) fn nominal_names(project: &Project) -> BTreeMap<Target, String> {
    let workspace = &project.workspace;
    let mut packages = BTreeMap::new();
    let mut pending = VecDeque::from([(&workspace.root, String::from("self"))]);
    while let Some((root, name)) = pending.pop_front() {
        if packages.contains_key(root) {
            continue;
        }
        for (alias, child) in &workspace.packages[root].dependencies {
            pending.push_back((child, format!("{name}.{alias}")));
        }
        packages.insert(root, name);
    }
    project
        .nominal_names()
        .into_keys()
        .map(|target| {
            let root = &project.files[&target.module].package_root;
            let package = packages.get(root).map_or("std", String::as_str);
            let module = if target.module == workspace.entry {
                String::from("entry")
            } else {
                target
                    .module
                    .strip_prefix(root)
                    .unwrap_or_else(|_| Path::new("module"))
                    .display()
                    .to_string()
            };
            let name = format!(
                "{}@{package}/{module}",
                target.definition.as_deref().unwrap()
            );
            (target, name)
        })
        .collect()
}

pub(super) fn payload(
    project: &Project,
    target: &Target,
    parts: &[Fragment],
    names: &BTreeMap<Target, String>,
) -> Result<Vec<String>, String> {
    parts
        .iter()
        .map(|part| {
            project
                .expand_part(&target.module, part, 0, names)
                .map(|ty| words(&ty).join(" "))
        })
        .collect()
}

struct Cases {
    variant: Nominal,
    added: BTreeSet<String>,
    removed: BTreeSet<String>,
    still_visible: bool,
}

pub(super) fn sites(
    old: &Project,
    client: &Project,
    before: &BTreeMap<String, Entry>,
    after: &BTreeMap<String, Entry>,
) -> BTreeMap<String, BTreeSet<Site>> {
    let changes = before
        .iter()
        .filter_map(|(name, prior)| {
            if prior.cases.is_empty() {
                return None;
            }
            let next = after.get(name);
            let added = next
                .into_iter()
                .flat_map(|entry| entry.cases.difference(&prior.cases))
                .cloned()
                .collect::<BTreeSet<_>>();
            let removed = prior
                .cases
                .iter()
                .filter(|case| next.is_none_or(|entry| !entry.cases.contains(*case)))
                .cloned()
                .collect::<BTreeSet<_>>();
            (!added.is_empty() || !removed.is_empty()).then(|| {
                (
                    name,
                    Cases {
                        variant: old.nominal(&prior.target),
                        added,
                        removed,
                        still_visible: next.is_some_and(|entry| !entry.cases.is_empty()),
                    },
                )
            })
        })
        .collect::<Vec<_>>();
    let mut impacts = BTreeMap::<String, BTreeSet<Site>>::new();
    if changes.is_empty() {
        return impacts;
    }
    for (file, module) in &client.files {
        if module.package_root != client.workspace.root {
            continue;
        }
        for def in module
            .module
            .definitions
            .iter()
            .filter(|def| !def.is_type_declaration() && !def.is_hole())
        {
            let Ok(linked) = client.link_definition(file, def) else {
                continue;
            };
            let Some(types) = &linked.linked_types else {
                continue;
            };
            if !linked.source.contains("match") {
                continue;
            }
            let mut analyze = |plan: &crate::composite::scalars::Plan| {
                for (name, change) in &changes {
                    let delta = CaseDelta {
                        variant: &change.variant,
                        added: &change.added,
                        removed: &change.removed,
                        still_visible: change.still_visible,
                    };
                    plan.match_impacts(types, &delta, |span, kind| {
                        if let Some(span) = linked.observation_span(span)
                            && let Some(file) = span.file.and_then(|file| {
                                (client.files[&file].package_root == client.workspace.root).then(
                                    || {
                                        file.strip_prefix(&client.workspace.root)
                                            .unwrap_or(&file)
                                            .to_owned()
                                    },
                                )
                            })
                        {
                            impacts.entry((*name).clone()).or_default().insert(Site {
                                file,
                                line: span.line,
                                byte_column: span.start + 1,
                                kind,
                            });
                        }
                    });
                }
            };
            if let Ok(Some(plan)) = linked.ordered_plan() {
                analyze(plan.scalar_plan());
            } else if let Ok(program) = linked.composite_program()
                && let Some(plan) = program.scalar_plan()
            {
                analyze(plan);
            }
        }
    }
    impacts
}
