//! Compare public declarations after resolution. Changes are review obligations,
//! never a compatibility certificate or an inference from package versions.
use super::{
    Fragment, PRELUDE, Project, Target,
    interface::{Declaration, Evidence},
};
use crate::source;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

mod matches;

#[derive(Debug, Serialize)]
pub struct Review {
    pub changes: Vec<Change>,
    pub limitations: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Change {
    pub name: String,
    pub aspect: &'static str,
    pub risk: Risk,
    pub evidence_required: bool,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub sites: Vec<Site>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    PotentiallyBreaking,
    EvidenceRequired,
    Added,
    Review,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Site {
    pub file: PathBuf,
    pub line: usize,
    pub byte_column: usize,
    pub kind: &'static str,
}

type Facts = BTreeMap<&'static str, Vec<String>>;
struct Entry {
    target: Target,
    owner: PathBuf,
    facts: Facts,
    cases: BTreeSet<String>,
}

fn words(text: &str) -> Vec<String> {
    source::scan(text)
        .tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, source::Kind::Comment | source::Kind::Doc))
        .map(|t| text[t.span].to_owned())
        .collect()
}

fn shape(facts: &mut Facts, text: &str) {
    let tokens = words(text.trim_start_matches(':'));
    let precision = tokens
        .iter()
        .filter(|t| matches!(t.as_str(), "F32" | "F64"))
        .cloned()
        .collect();
    facts.insert("precision", precision);
    let labels = tokens
        .windows(2)
        .filter(|pair| pair[1] == ":")
        .map(|pair| pair[0].clone())
        .collect();
    facts.insert("field_order", labels);
    facts.insert("signature", vec![tokens.join(" ")]);
}

fn inventory(project: &Project) -> Result<BTreeMap<String, Entry>, String> {
    let root = &project.workspace.entry;
    let nominal_names = matches::nominal_names(project);
    let mut pending = vec![(root.clone(), String::new())];
    let mut entries = BTreeMap::new();
    while let Some((owner, prefix)) = pending.pop() {
        for (local, binding) in &project.files[&owner].bindings {
            if !binding.public {
                continue;
            }
            if entries.len() >= 16_384 {
                return Err("API review exceeds 16384 public paths".into());
            }
            let name = format!("{prefix}{local}");
            let item = project.interface_item(root, &name, false, true)?;
            let mut facts = Facts::new();
            if let Some(codec) = item.codec {
                // Compare the wire layout without declaration locations or
                // alias spellings, which are documentation provenance.
                facts.insert("codec_format", vec![codec.format().into()]);
                facts.insert("codec_version", vec![codec.version().to_string()]);
                facts.insert("codec_layout", vec![codec.layout()]);
            }
            let mut case_names = BTreeSet::new();
            let kind = match item.declaration {
                Declaration::Namespace => {
                    pending.push((item.origin.module.clone(), format!("{name}.")));
                    "namespace"
                }
                Declaration::TypeAlias { expanded, body, .. } => {
                    shape(&mut facts, expanded.as_deref().unwrap_or(&body.text));
                    "type"
                }
                Declaration::Variant {
                    opaque,
                    parameters,
                    cases,
                    ..
                } => {
                    facts.insert("opaque", vec![opaque.to_string()]);
                    if !parameters.is_empty() {
                        facts.insert("type_arity", vec![parameters.len().to_string()]);
                    }
                    if let Some(cases) = cases {
                        let mut signatures = Vec::new();
                        for case in cases {
                            case_names.insert(case.name.text.clone());
                            let payload = matches::payload(
                                project,
                                item.origin,
                                &case.payload,
                                &nominal_names,
                            )?;
                            signatures.push(format!("{}({})", case.name.text, payload.join(", ")));
                        }
                        facts.insert("cases", signatures);
                    }
                    "variant"
                }
                Declaration::Constructor { variant, payload } => {
                    let owner = Target {
                        module: item.origin.module.clone(),
                        definition: Some(variant.into()),
                    };
                    facts.insert("variant", vec![nominal_names[&owner].clone()]);
                    facts.insert("case", vec![item.origin.definition.clone().unwrap()]);
                    facts.insert(
                        "payload",
                        matches::payload(project, item.origin, payload, &nominal_names)?,
                    );
                    "constructor"
                }
                Declaration::Definition {
                    parameters,
                    expanded,
                    inferred_signature,
                    clauses,
                    inferred_requirements,
                    effects,
                    evidence,
                    target_support,
                    ..
                } => {
                    facts.insert(
                        "arity",
                        vec![
                            parameters
                                .as_ref()
                                .map_or_else(|| "value".into(), |p| p.len().to_string()),
                        ],
                    );
                    if let Some(signature) = expanded.or(inferred_signature) {
                        shape(&mut facts, &signature);
                    } else {
                        facts.insert("signature", vec!["unknown".into()]);
                    }
                    for clause in clauses {
                        let tokens = words(&clause.text);
                        let aspect = if tokens.first().is_some_and(|s| s == "requires") {
                            "requires"
                        } else {
                            "ensures"
                        };
                        facts.entry(aspect).or_default().push(tokens.join(" "));
                    }
                    facts.insert(
                        "inferred_requirements",
                        inferred_requirements.into_iter().collect(),
                    );
                    facts.insert(
                        "effects",
                        effects.inferred.iter().map(|s| s.to_string()).collect(),
                    );
                    if effects.no_suspend {
                        facts.insert("no_suspend", vec!["required".into()]);
                    }
                    facts.insert(
                        "latent_stream_effects",
                        effects
                            .latent_stream_effects
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                    );
                    facts.insert(
                        "latent_stream_failures",
                        effects
                            .latent_stream_checked_failures
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                    );
                    facts.insert(
                        "failures",
                        effects
                            .checked_failures
                            .iter()
                            .map(|s| s.to_string())
                            .collect(),
                    );
                    if let Some(bound) = &effects.declared {
                        facts.insert("effect_bound", vec![format!("{bound:?}")]);
                    }
                    facts.insert(
                        "callbacks",
                        effects
                            .callback_variables
                            .iter()
                            .cloned()
                            .chain(effects.unresolved_callback.then(|| "?".into()))
                            .collect(),
                    );
                    facts.insert(
                        "implementation",
                        vec![
                            match evidence {
                                Evidence::Missing => "missing",
                                Evidence::Conditional { .. } => "conditional",
                                Evidence::Unresolved => "present",
                            }
                            .into(),
                        ],
                    );
                    facts.insert(
                        "targets",
                        target_support
                            .into_iter()
                            .map(|(name, status)| format!("{name}={}", status.label()))
                            .collect(),
                    );
                    // Track changes in explicit numeric policy even if the public
                    // result type is unchanged. Do not publish helper bodies.
                    let mut policies = vec![];
                    for target in project.reachable(item.origin) {
                        if let Some(def) = project.definition(&target) {
                            for part in &def.body {
                                policies.extend(words(&part.text).into_iter().filter(|s| {
                                    matches!(
                                        s.as_str(),
                                        "toF32"
                                            | "toF64"
                                            | "toI64"
                                            | "toU8"
                                            | "toInt"
                                            | "quotient"
                                            | "lower"
                                            | "upper"
                                            | "round"
                                            | "floor"
                                            | "ceil"
                                    )
                                }));
                            }
                        }
                    }
                    policies.sort();
                    facts.insert("numeric_policy", policies);
                    "definition"
                }
            };
            facts.insert("kind", vec![kind.into()]);
            entries.insert(
                name,
                Entry {
                    owner: owner.clone(),
                    target: item.origin.clone(),
                    facts,
                    cases: case_names,
                },
            );
        }
    }
    Ok(entries)
}

fn sites(
    consumer: &Project,
    owner: &Path,
    local: &str,
    target: Option<&Target>,
) -> Result<Vec<Site>, String> {
    let mut sites = BTreeSet::new();
    for (path, file) in &consumer.files {
        if file.package_root != consumer.workspace.root {
            continue;
        }
        let mut add = |at: &Fragment, kind| {
            sites.insert(Site {
                file: path
                    .strip_prefix(&consumer.workspace.root)
                    .unwrap_or(path)
                    .to_owned(),
                line: at.line + 1,
                byte_column: at.start + 1,
                kind,
            });
        };
        let Some(target) = target else {
            for (origin, at) in &file.wildcards {
                if origin == owner
                    && (file.bindings.contains_key(local) || PRELUDE.contains(&local))
                {
                    add(at, "wildcard_collision");
                }
            }
            continue;
        };
        for binding in file.bindings.values() {
            if binding
                .upstream
                .iter()
                .any(|hop| hop.module == owner && hop.name == local)
            {
                add(&binding.site, "import");
            }
        }
        let mut reference = |r: &super::Reference| {
            if &r.target == target {
                add(&r.site, "reference");
            }
        };
        for r in file.references.values().flatten() {
            reference(r);
        }
        for def in &file.module.definitions {
            for r in consumer.predicate_calls(file, def)? {
                reference(&r);
            }
            for part in &def.signature {
                for path in super::aliases::type_paths(part) {
                    if file.bindings.contains_key(&path[0].text)
                        && let Some(r) = consumer.resolve_reference(file, &path)?
                    {
                        reference(&r);
                    }
                }
            }
        }
    }
    Ok(sites.into_iter().collect())
}

pub fn compare(old: &Project, new: &Project, consumer: Option<&Project>) -> Result<Review, String> {
    use Risk::*;
    let before = inventory(old)?;
    let after = inventory(new)?;
    let mut changes = vec![];
    if let Some(client) = consumer
        && old.files.iter().any(|(file, source)| {
            client
                .files
                .get(file)
                .is_none_or(|f| f.snapshot != source.snapshot)
        })
    {
        return Err("consumer must resolve the old entry at the same source snapshot".into());
    }
    let match_impacts = consumer.map_or_else(BTreeMap::new, |client| {
        matches::sites(old, client, &before, &after)
    });
    for name in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let prior = before.get(name);
        let next = after.get(name);
        let mut deltas = vec![];
        match (prior, next) {
            (Some(a), Some(b)) => {
                for &aspect in a
                    .facts
                    .keys()
                    .chain(b.facts.keys())
                    .collect::<BTreeSet<_>>()
                {
                    let x = a.facts.get(aspect).cloned().unwrap_or_default();
                    let y = b.facts.get(aspect).cloned().unwrap_or_default();
                    if x == y {
                        continue;
                    }
                    let risk = match aspect {
                        "requires" | "inferred_requirements" if y.iter().all(|v| x.contains(v)) => {
                            EvidenceRequired
                        }
                        "ensures" if x.iter().all(|v| y.contains(v)) => EvidenceRequired,
                        "effects" | "failures" if y.iter().all(|v| x.contains(v)) => Risk::Review,
                        "implementation" if y == ["present"] => EvidenceRequired,
                        "codec_format" | "codec_version" | "codec_layout" if x.is_empty() => Added,
                        _ => PotentiallyBreaking,
                    };
                    deltas.push((aspect, risk, x, y));
                }
            }
            (Some(a), None) => deltas.push((
                "removed",
                PotentiallyBreaking,
                a.facts["kind"].clone(),
                vec![],
            )),
            (None, Some(b)) => deltas.push(("added", Added, vec![], b.facts["kind"].clone())),
            _ => unreachable!(),
        }
        if deltas.is_empty() {
            continue;
        }
        let (parent, local) = name.rsplit_once('.').unwrap_or(("", name));
        let owner = if parent.is_empty() {
            Some(&old.workspace.entry)
        } else {
            before.get(parent).map(|e| &e.target.module)
        };
        let affected = if let (Some(client), Some(owner)) = (consumer, owner) {
            sites(
                client,
                prior.map_or(owner, |e| &e.owner),
                local,
                prior.map(|e| &e.target),
            )?
        } else {
            vec![]
        };
        for (aspect, mut risk, x, y) in deltas {
            if aspect == "added" && !affected.is_empty() {
                risk = PotentiallyBreaking;
            }
            let evidence_required = matches!(risk, EvidenceRequired)
                || (aspect == "ensures" && y.iter().any(|v| !x.contains(v)))
                || (matches!(aspect, "requires" | "inferred_requirements")
                    && x.iter().any(|v| !y.contains(v)));
            let mut sites = affected.clone();
            if matches!(aspect, "cases" | "removed")
                && let Some(impacts) = match_impacts.get(name)
            {
                sites.extend(impacts.iter().cloned());
                sites.sort_unstable();
                sites.dedup();
            }
            changes.push(Change {
                name: name.clone(),
                aspect,
                risk,
                evidence_required,
                before: x,
                after: y,
                sites,
            });
        }
    }
    Ok(self::Review {
        changes,
        limitations: vec![
            "Structural review only; no implication, behavior or compatibility proof.",
            "The match review rechecks added and removed case names in type-checked consumer scalar definitions. It skips unavailable bodies and does not recompile the consumer against the new library.",
            "Wire review covers declared public codec schemas; it cannot infer formats implemented by library code.",
            "Consumer references are candidates by resolved target; aliases may share a target.",
        ],
    })
}
