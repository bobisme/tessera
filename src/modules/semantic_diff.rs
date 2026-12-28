//! Static, read-only review of resolved package snapshots.
mod analysis;
mod inventory;

use super::{Project, Workspace, api_diff};
pub use analysis::{Contracts, Diagnostic, Diagnostics, Facts, FailureSite, Plan, Schema};
use inventory::{Declaration, Inventory};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

/// Read-only loader, selecting the public library interface and including
/// every production module in the root package for caller analysis.
pub fn load(path: &Path) -> Result<Project, String> {
    load_with_overlays(path, BTreeMap::new())
}

/// Resolve staged buffers with the same scope and package metadata as
/// [`load`]. Use a separate staged directory for file additions/removals or
/// manifest changes. Overlay keys are canonical paths of existing files.
pub fn load_with_overlays(
    path: &Path,
    overlays: BTreeMap<PathBuf, String>,
) -> Result<Project, String> {
    let mut workspace = Workspace::discover_observed(path)?;
    let package = &workspace.packages[&workspace.root];
    if package.version.is_none() {
        return Err("semantic diff requires a package snapshot (tessera.toml)".into());
    }
    if (path.is_dir() || path.ends_with("tessera.toml"))
        && let Some(lib) = &package.library
    {
        workspace.entry.clone_from(lib);
    }
    let expected: Vec<_> = overlays
        .iter()
        .map(|(file, text)| (file.clone(), blake3::hash(text.as_bytes())))
        .collect();
    let project = Project::package_from_overlays(workspace, overlays)?;
    for (file, snapshot) in expected {
        if project.files.get(&file).is_none_or(|source| {
            source.snapshot != snapshot || super::stdlib::is_root(&source.package_root)
        }) {
            return Err(format!(
                "staged source is outside the resolved review scope: {}",
                file.display()
            ));
        }
    }
    Ok(project)
}

/// A relocatable guard for the resolved production sources and package
/// configuration. Re-resolve the same scope before checking this guard.
/// It does not identify unobserved files or atomically lock a filesystem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SnapshotId(String);

impl SnapshotId {
    pub fn of(project: &Project) -> Result<Self, String> {
        let (roots, ids) = project.package_order();
        let packages = roots
            .iter()
            .map(|&root| {
                let p = &project.workspace.packages[root];
                let git = project.workspace.observation_git.get(root);
                Ok((
                    &p.name,
                    &p.version,
                    &p.edition,
                    relative(root, Some(&p.source)),
                    relative(root, p.library.as_deref()),
                    relative(root, p.main.as_deref()),
                    p.dependencies
                        .iter()
                        .map(|(alias, child)| (alias, ids[child]))
                        .collect::<Vec<_>>(),
                    policy(p.grants.as_ref())?,
                    git.map(|g| (&g.origin, &g.commit, &g.subtree)),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let source = project.source_snapshot().to_hex().to_string();
        let entry = relative(&project.workspace.root, Some(&project.workspace.entry));
        let allowed: Vec<_> = roots
            .iter()
            .map(|&root| (ids[root], allowed(&project.workspace.packages[root])))
            .filter(|(_, allowed)| !allowed.is_empty())
            .collect();
        // A project that allows nothing keeps the ID that it had before.
        if !allowed.is_empty() {
            return hash(
                "tessera semantic review snapshot v1",
                &(source, entry, packages, allowed),
            )
            .map(Self);
        }
        hash(
            "tessera semantic review snapshot v1",
            &(source, entry, packages),
        )
        .map(Self)
    }
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub version: u8,
    pub before: SnapshotId,
    pub after: SnapshotId,
    pub interface: api_diff::Review,
    pub authority: Vec<AuthorityChange>,
    pub permissions: Vec<PermissionChange>,
    pub specification_changes: Vec<SpecificationChange>,
    pub retargeted_exports: Vec<ExportChange>,
    pub renames: Vec<Rename>,
    pub definitions: Vec<DefinitionChange>,
    pub diagnostics: analysis::Diagnostics,
    pub evidence: EvidenceReview,
    pub suspension: &'static str,
    pub limitations: &'static [&'static str],
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DefinitionId {
    /// Dependency alias path from the selected package; empty for the root.
    pub package: Vec<String>,
    pub file: PathBuf,
    pub name: String,
}

/// A source-level mismatch with an existing specification, not an implication check.
#[derive(Debug, Serialize)]
pub struct SpecificationChange {
    pub definition: DefinitionId,
    pub reason: &'static str,
    pub dependency: Option<DefinitionId>,
    pub export: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Location {
    pub package: Vec<String>,
    pub file: PathBuf,
    pub line: usize,
    pub byte_column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Dependency {
    pub target: DefinitionId,
    pub site: Location,
    pub kind: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AuthorityChange {
    pub package: Vec<String>,
    pub before: Option<&'static str>,
    pub after: Option<&'static str>,
    /// Manifest fields whose values changed between two allowlists.
    pub changed_fields: Vec<String>,
}

/// What a package lets one that it uses do, in `tessera.permissions.toml`.
#[derive(Debug, Serialize)]
pub struct PermissionChange {
    pub package: Vec<String>,
    /// The name of the other one in its `[dependencies]`.
    pub dependency: String,
    pub added: Vec<&'static str>,
    pub removed: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct ExportChange {
    pub name: String,
    pub before: DefinitionId,
    pub after: DefinitionId,
}

#[derive(Debug, Serialize)]
pub struct Rename {
    pub before: DefinitionId,
    pub after: DefinitionId,
    /// Unique same-module match of normalized syntax and resolved dependencies.
    /// Public paths can still break and evidence may still need rechecking.
    pub basis: &'static str,
}

#[derive(Debug, Serialize)]
pub struct DefinitionChange {
    pub before: Option<DefinitionId>,
    pub after: Option<DefinitionId>,
    pub aspects: Vec<&'static str>,
    pub old: Option<DefinitionSide>,
    pub new: Option<DefinitionSide>,
}

#[derive(Debug, Serialize)]
pub struct DefinitionSide {
    pub declaration: Location,
    pub dependencies: Vec<Dependency>,
    pub facts: Facts,
    pub plan: Plan,
}

#[derive(Debug, Serialize)]
pub struct EvidenceReview {
    /// Evidence bound to the whole review snapshot needs rechecking if it
    /// changes, even when no declaration change was observed.
    pub snapshot_changed: bool,
    /// Candidate obligations, not an inventory of existing proof receipts.
    pub recheck: Vec<EvidenceChange>,
}

#[derive(Debug, Serialize)]
pub struct EvidenceChange {
    pub before: DefinitionId,
    pub after: Option<DefinitionId>,
    pub reasons: Vec<&'static str>,
}

fn relative<'a>(root: &Path, file: Option<&'a Path>) -> Option<&'a Path> {
    file.map(|file| file.strip_prefix(root).unwrap_or(file))
}

type Policy = BTreeMap<String, Value>;
/// Each permission with the name of the package that has it.
type Allowed<'a> = BTreeSet<(&'a str, &'static str)>;

fn allowed(package: &super::Package) -> Allowed<'_> {
    let entries = package.permissions.iter();
    entries
        .flat_map(|(alias, names)| names.iter().map(move |name| (alias.as_str(), *name)))
        .collect()
}

fn permission_changes(a: &Inventory<'_>, b: &Inventory<'_>) -> Vec<PermissionChange> {
    let mut changes = BTreeMap::new();
    let packages: BTreeSet<_> = a.allowed.keys().chain(b.allowed.keys()).collect();
    let none = Allowed::new();
    for package in packages {
        let old = a.allowed.get(package).unwrap_or(&none);
        let new = b.allowed.get(package).unwrap_or(&none);
        for (alias, name) in old.symmetric_difference(new) {
            let change = changes
                .entry((package, alias))
                .or_insert_with(|| PermissionChange {
                    package: package.clone(),
                    dependency: (*alias).to_owned(),
                    added: vec![],
                    removed: vec![],
                });
            if new.contains(&(*alias, *name)) {
                change.added.push(*name);
            } else {
                change.removed.push(*name);
            }
        }
    }
    changes.into_values().collect()
}

fn policy(grants: Option<&super::EffectGrants>) -> Result<Option<Policy>, String> {
    grants
        .map(|grants| {
            let Value::Object(fields) = serde_json::to_value(grants).map_err(|e| e.to_string())?
            else {
                return Err("expected a package grant object".into());
            };
            Ok(fields.into_iter().collect())
        })
        .transpose()
}

fn hash(key: &str, value: &impl Serialize) -> Result<String, String> {
    let encoded = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    Ok(blake3::Hasher::new_derive_key(key)
        .update(&encoded)
        .finalize()
        .to_hex()
        .to_string())
}

/// Compare already-resolved projects, including projects staged through
/// `Project::package_from_overlays`. No reads, writes, proof runs, program
/// runs, provider calls or fetches are required for comparison.
pub fn compare(old: &Project, new: &Project) -> Result<Review, String> {
    let before = SnapshotId::of(old)?;
    let after = SnapshotId::of(new)?;
    let a = Inventory::new(old)?;
    let b = Inventory::new(new)?;
    let interface = api_diff::compare(old, new, None)?;
    let renames = inventory::renames(&a, &b);
    let mapped: BTreeMap<_, _> = renames.iter().map(|r| (&r.before, &r.after)).collect();
    let renamed_to: BTreeSet<_> = mapped.values().copied().collect();
    let old_exports = a.exports()?;
    let new_exports = b.exports()?;
    let specification_changes =
        inventory::specification_changes(&a, &b, &old_exports, &new_exports);
    let retargeted_exports = old_exports
        .into_iter()
        .filter_map(|(name, before)| {
            let after = new_exports.get(&name)?;
            (&before != after).then(|| ExportChange {
                name,
                before,
                after: after.clone(),
            })
        })
        .collect();
    let mut changes = BTreeMap::new();
    let packages = a
        .policies
        .keys()
        .chain(b.policies.keys())
        .collect::<BTreeSet<_>>();
    let authority: Vec<_> = packages
        .into_iter()
        .filter_map(|package| {
            let old = a.policies.get(package);
            let new = b.policies.get(package);
            let label = |p: &Option<Policy>| {
                if p.is_some() {
                    "allowlist"
                } else {
                    "no_package_bound"
                }
            };
            (old != new && (old.is_some_and(Option::is_some) || new.is_some_and(Option::is_some)))
                .then(|| AuthorityChange {
                    package: package.clone(),
                    before: old.map(label),
                    after: new.map(label),
                    changed_fields: match (old, new) {
                        (Some(Some(old)), Some(Some(new))) => old
                            .keys()
                            .chain(new.keys())
                            .filter(|key| old.get(*key) != new.get(*key))
                            .cloned()
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect(),
                        _ => vec![],
                    },
                })
        })
        .collect();
    let authority_packages: BTreeSet<_> = authority.iter().map(|c| &c.package).collect();

    for id in a
        .declarations
        .keys()
        .chain(b.declarations.keys())
        .collect::<BTreeSet<_>>()
    {
        if renamed_to.contains(id) {
            continue;
        }
        let old = a.declarations.get(id);
        let next_id = mapped.get(id).copied().unwrap_or(id);
        let new = b.declarations.get(next_id);
        let mut aspects = BTreeSet::new();
        match (old, new) {
            (Some(x), Some(y)) => {
                if id != next_id {
                    aspects.insert("rename_candidate");
                }
                if x.form != y.form {
                    aspects.insert("declaration_changed");
                }
                let old_links = x
                    .links
                    .iter()
                    .map(|r| (r.kind, mapped.get(&r.target).copied().unwrap_or(&r.target)));
                if !old_links.eq(y.links.iter().map(|r| (r.kind, &r.target))) {
                    aspects.insert("resolved_dependencies_changed");
                }
            }
            (Some(_), None) => {
                aspects.insert("removed");
            }
            (None, Some(_)) => {
                aspects.insert("added");
            }
            _ => unreachable!(),
        }
        if authority_packages.contains(&id.package) {
            aspects.insert("package_authority_changed");
        }
        if !aspects.is_empty() {
            changes.insert(id.clone(), aspects);
        }
    }
    // Keep source-only evidence invalidation separate from semantic impacts.
    let mut receipt_changes = BTreeMap::new();
    for (id, prior) in &a.declarations {
        let next = mapped.get(id).copied().unwrap_or(id);
        if let Some(current) = b.declarations.get(next)
            && prior.provenance != current.provenance
        {
            receipt_changes.insert(id.clone(), BTreeSet::from(["source_provenance_changed"]));
        }
    }
    let reverse: BTreeMap<_, _> = reverse_edges(&a, &b, &renames);
    propagate(&mut changes, &reverse, "dependency_changed");
    propagate(
        &mut receipt_changes,
        &reverse,
        "dependency_provenance_changed",
    );
    let recheck = changes
        .keys()
        .chain(receipt_changes.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| {
            let prior = a.declarations.get(id)?;
            if !prior.executable {
                return None;
            }
            let next = mapped.get(id).copied().unwrap_or(id);
            Some(EvidenceChange {
                before: id.clone(),
                after: b.declarations.contains_key(next).then(|| next.clone()),
                reasons: changes
                    .get(id)
                    .into_iter()
                    .chain(receipt_changes.get(id))
                    .flatten()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            })
        })
        .collect();
    let mut diagnostics = analysis::Diagnostics::new(&a, &b);
    let definitions = changes
        .into_iter()
        .map(|(id, aspects)| {
            let next = mapped.get(&id).copied().unwrap_or(&id);
            let old = a.declarations.get(&id);
            let new = b.declarations.get(next);
            let x = old.map(|item| analyze(&a, item, &mut diagnostics.before));
            let y = new.map(|item| analyze(&b, item, &mut diagnostics.after));
            let mut aspects: Vec<_> = aspects.into_iter().collect();
            if let (Some(x), Some(y)) = (&x, &y) {
                if x.facts.contracts != y.facts.contracts {
                    aspects.push("contracts_changed");
                }
                if x.facts.capabilities != y.facts.capabilities {
                    aspects.push("capabilities_changed");
                }
                if x.facts.suspension != y.facts.suspension {
                    aspects.push("suspension_changed");
                }
                if x.facts.schema != y.facts.schema {
                    aspects.push("schema_changed");
                }
                if x.plan != y.plan {
                    aspects.push("plan_changed");
                }
            }
            DefinitionChange {
                before: old.map(|_| id.clone()),
                after: new.map(|_| next.clone()),
                aspects,
                old: x,
                new: y,
            }
        })
        .collect();
    diagnostics.finish();
    Ok(Review {
        version: 1,
        evidence: EvidenceReview {
            snapshot_changed: before != after,
            recheck,
        },
        before,
        after,
        interface,
        authority,
        permissions: permission_changes(&a, &b),
        specification_changes,
        retargeted_exports,
        renames,
        definitions,
        diagnostics,
        suspension: "static_possible",
        limitations: &[
            "Static review: no equivalence, compatibility or proof claim. Rename matches are candidates, and a renamed export may still break callers.",
            "Caller edges are resolved source references, including contracts and types; dynamic callbacks, unsupported constructs and unseen consumers may add dependencies.",
            "Dependency packages contribute only loaded modules; added or removed definitions in them may reflect a change in what is reachable.",
            "Checks and plans cover affected definitions in available frontends; plans are descriptive summaries, not a guarantee of failure order or native code behavior.",
            "Suspension summaries cover possible calls and latent stream pulls. Missing facts are unknown; provider implementations can complete immediately.",
            "Evidence entries request rechecking; they do not assert that evidence exists or that a theorem key changed. Out-of-scope files and external assumptions are not reviewed.",
        ],
    })
}

fn analyze(
    inventory: &Inventory<'_>,
    declaration: &Declaration,
    diagnostics: &mut Vec<analysis::Diagnostic>,
) -> DefinitionSide {
    let (facts, plan) = analysis::inspect(inventory, declaration, diagnostics);
    DefinitionSide {
        declaration: declaration.site.clone(),
        dependencies: declaration.links.clone(),
        facts,
        plan,
    }
}

fn reverse_edges(
    a: &Inventory<'_>,
    b: &Inventory<'_>,
    renames: &[Rename],
) -> BTreeMap<DefinitionId, BTreeSet<DefinitionId>> {
    let prior: BTreeMap<_, _> = renames.iter().map(|r| (&r.after, &r.before)).collect();
    let mut reverse = BTreeMap::<_, BTreeSet<_>>::new();
    for (id, declaration) in a.declarations.iter().chain(&b.declarations) {
        for edge in &declaration.links {
            let callee = prior.get(&edge.target).copied().unwrap_or(&edge.target);
            reverse
                .entry(callee.clone())
                .or_default()
                .insert(prior.get(id).copied().unwrap_or(id).clone());
        }
    }
    reverse
}

fn propagate(
    changes: &mut BTreeMap<DefinitionId, BTreeSet<&'static str>>,
    reverse: &BTreeMap<DefinitionId, BTreeSet<DefinitionId>>,
    reason: &'static str,
) {
    let mut pending: VecDeque<_> = changes.keys().cloned().collect();
    let mut visited = BTreeSet::new();
    while let Some(id) = pending.pop_front() {
        if visited.insert(id.clone()) {
            for caller in reverse
                .get(&id)
                .into_iter()
                .flatten()
                .filter(|caller| **caller != id)
            {
                changes.entry(caller.clone()).or_default().insert(reason);
                pending.push_back(caller.clone());
            }
        }
    }
}
