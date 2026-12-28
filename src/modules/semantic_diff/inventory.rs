use super::{
    DefinitionId, Dependency, Location, Policy, Rename, SpecificationChange, hash, policy,
};
use crate::{
    SourceSpan,
    modules::{
        Definition, Fragment, Project, Reference, Resolved, Target, aliases::type_paths, stdlib,
    },
    source,
    syntax_tree::compound_symbols,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) struct Declaration {
    pub target: Target,
    pub site: Location,
    pub form: String,
    pub provenance: String,
    pub executable: bool,
    pub links: Vec<Dependency>,
}

pub(super) struct Inventory<'a> {
    pub project: &'a Project,
    packages: BTreeMap<PathBuf, Vec<String>>,
    pub policies: BTreeMap<Vec<String>, Option<Policy>>,
    pub(super) allowed: BTreeMap<Vec<String>, super::Allowed<'a>>,
    pub declarations: BTreeMap<DefinitionId, Declaration>,
}

pub(super) fn specification_changes(
    old: &Inventory<'_>,
    new: &Inventory<'_>,
    old_exports: &BTreeMap<String, DefinitionId>,
    new_exports: &BTreeMap<String, DefinitionId>,
) -> Vec<SpecificationChange> {
    let mut changes = Vec::new();
    for (id, declaration) in &old.declarations {
        let definition = old.project.definition(&declaration.target).unwrap();
        if definition.spec.is_none() && definition.clauses.is_empty() {
            continue;
        }
        let mut changed = |reason, dependency, export| {
            changes.push(SpecificationChange {
                definition: id.clone(),
                reason,
                dependency,
                export,
            });
        };
        let Some(candidate) = new.declarations.get(id) else {
            changed("protected_definition_removed", None, None);
            continue;
        };
        let next = new.project.definition(&candidate.target).unwrap();
        if specification_header(definition) != specification_header(next)
            || !specification_links(declaration).eq(specification_links(candidate))
        {
            changed("protected_specification_changed", None, None);
        }
        for (name, _) in old_exports.iter().filter(|(_, target)| *target == id) {
            if new_exports.get(name) != Some(id) {
                changed("protected_export_changed", None, Some(name.clone()));
            }
        }

        let mut pending: Vec<_> = specification_links(declaration).map(|(_, id)| id).collect();
        let mut visited = BTreeSet::new();
        while let Some(dependency) = pending.pop() {
            if !visited.insert(dependency) {
                continue;
            }
            // Stdlib is supplied by the trusted Tessera build.
            let Some(previous) = old.declarations.get(dependency) else {
                continue;
            };
            if new
                .declarations
                .get(dependency)
                .is_none_or(|next| previous.form != next.form || !links(previous).eq(links(next)))
            {
                changed(
                    "protected_dependency_changed",
                    Some(dependency.clone()),
                    None,
                );
            }
            pending.extend(previous.links.iter().map(|link| &link.target));
        }
    }
    changes
}

fn texts(parts: &[Fragment]) -> Vec<&str> {
    parts.iter().map(|part| part.text.as_str()).collect()
}

fn specification_header(definition: &Definition) -> impl PartialEq + '_ {
    (
        definition.public,
        definition.parameters.as_deref().map(texts),
        texts(&definition.signature),
        definition.effects.as_deref().map(texts),
        definition.no_suspend.is_some(),
        definition.spec.is_some(),
        texts(&definition.clauses),
    )
}

fn links(declaration: &Declaration) -> impl Iterator<Item = (&'static str, &DefinitionId)> {
    declaration
        .links
        .iter()
        .map(|link| (link.kind, &link.target))
}

fn specification_links(
    declaration: &Declaration,
) -> impl Iterator<Item = (&'static str, &DefinitionId)> {
    links(declaration).filter(|(kind, _)| matches!(*kind, "contract" | "type"))
}

impl<'a> Inventory<'a> {
    pub fn new(project: &'a Project) -> Result<Self, String> {
        let (roots, _) = project.package_order();
        let mut packages = BTreeMap::from([(project.workspace.root.clone(), Vec::new())]);
        for root in &roots {
            for (alias, child) in &project.workspace.packages[*root].dependencies {
                let mut route = packages[*root].clone();
                route.push(alias.clone());
                packages.entry(child.clone()).or_insert(route);
            }
        }
        let allowed = roots
            .iter()
            .map(|root| {
                let package = &project.workspace.packages[*root];
                (packages[*root].clone(), super::allowed(package))
            })
            .collect();
        let policies = roots
            .into_iter()
            .map(|root| {
                Ok((
                    packages[root].clone(),
                    policy(project.workspace.packages[root].grants.as_ref())?,
                ))
            })
            .collect::<Result<_, String>>()?;
        packages.insert(stdlib::root().to_owned(), vec!["std".into()]);
        let mut result = Self {
            project,
            packages,
            policies,
            allowed,
            declarations: BTreeMap::new(),
        };
        for (path, file) in &project.files {
            if stdlib::is_root(&file.package_root) {
                continue;
            }
            for def in &file.module.definitions {
                let target = Target {
                    module: path.clone(),
                    definition: Some(def.name.text.clone()),
                };
                let references = references(project, file, def)?;
                let links = references
                    .iter()
                    .map(|(&(line, column, _, kind), target)| Dependency {
                        target: result.id(target),
                        site: result.location(path, line + 1, column + 1),
                        kind,
                    })
                    .collect();
                let form = form(def, &references)?;
                let p = &project.workspace.packages[&file.package_root];
                let provenance = hash(
                    "tessera semantic declaration provenance v1",
                    &(&p.name, &p.version, &p.edition, def),
                )?;
                result.declarations.insert(
                    result.id(&target),
                    Declaration {
                        target,
                        site: result.location(path, def.name.line + 1, def.name.start + 1),
                        form,
                        provenance,
                        executable: !def.is_type_declaration(),
                        links,
                    },
                );
            }
        }
        Ok(result)
    }

    pub fn exports(&self) -> Result<BTreeMap<String, DefinitionId>, String> {
        let mut pending = vec![(&self.project.workspace.entry, String::new())];
        let mut exports = BTreeMap::new();
        let mut visited = 0;
        while let Some((file, prefix)) = pending.pop() {
            for (local, binding) in &self.project.files[file].bindings {
                if !binding.public {
                    continue;
                }
                visited += 1;
                if visited > 16_384 {
                    return Err("semantic review exceeds 16384 public paths".into());
                }
                let name = format!("{prefix}{local}");
                if binding.target.definition.is_some() {
                    exports.insert(name, self.id(&binding.target));
                } else {
                    pending.push((&binding.target.module, format!("{name}.")));
                }
            }
        }
        Ok(exports)
    }

    fn id(&self, target: &Target) -> DefinitionId {
        let site = self.location(&target.module, 1, 1);
        DefinitionId {
            package: site.package,
            file: site.file,
            name: target.definition.clone().unwrap_or_default(),
        }
    }

    pub fn location(&self, path: &Path, line: usize, byte_column: usize) -> Location {
        let root = &self.project.files[path].package_root;
        Location {
            package: self.packages[root].clone(),
            file: path.strip_prefix(root).unwrap_or(path).to_owned(),
            line,
            byte_column,
        }
    }

    pub fn span(&self, span: &SourceSpan) -> Option<Location> {
        let path = span.file.as_deref()?;
        self.project
            .files
            .contains_key(path)
            .then(|| self.location(path, span.line, span.start + 1))
    }
}

type References = BTreeMap<(usize, usize, usize, &'static str), Target>;

fn references(project: &Project, file: &Resolved, def: &Definition) -> Result<References, String> {
    let mut found = BTreeMap::new();
    let mut add = |kind, reference: &Reference| {
        let site = &reference.site;
        found.insert(
            (site.line, site.start, site.end, kind),
            reference.target.clone(),
        );
    };
    for reference in &file.references[&def.name.text] {
        if def.body.iter().any(|part| {
            reference.site.line == part.line
                && reference.site.start >= part.start
                && reference.site.end <= part.end
        }) {
            add("body", reference);
        }
    }
    for reference in project.predicate_calls(file, def)? {
        add("contract", &reference);
    }
    for part in def.signature.iter().chain(def.type_parts()) {
        for path in type_paths(part) {
            if file.bindings.contains_key(&path[0].text)
                && let Some(reference) = project.resolve_reference(file, &path)?
            {
                add("type", &reference);
            }
        }
    }
    // Constructor calls also depend on the nominal declaration (including
    // the private representation of an opaque type).
    if let Some(owner) = &def.constructor_of {
        add(
            "nominal_owner",
            &Reference {
                target: Target {
                    module: file.module.file.clone(),
                    definition: Some(owner.clone()),
                },
                site: def.name.clone(),
                constant: false,
                through: vec![],
                edits: vec![],
            },
        );
    }
    Ok(found)
}

fn fragment(part: &Fragment, references: &References) -> String {
    let mut rewritten = String::new();
    let mut cursor = 0;
    let last = part.position(part.text.len());
    for (&(line, start, end, _), _) in references
        .range((part.line, part.start, 0, "")..)
        .take_while(|((line, start, _, _), _)| (*line, *start) < last)
    {
        let at = part.offset(line, start);
        if at >= cursor && (line, end) <= last {
            rewritten.push_str(&part.text[cursor..at]);
            rewritten.push('\u{1f}');
            cursor = at + (end - start);
        }
    }
    rewritten.push_str(&part.text[cursor..]);
    rewritten
}

fn tokens(text: &str) -> Vec<&str> {
    compound_symbols(text, source::scan(text).tokens)
        .into_iter()
        .filter(|t| !matches!(t.kind, source::Kind::Comment | source::Kind::Doc))
        .map(|t| &text[t.span])
        .collect()
}

fn form(def: &Definition, refs: &References) -> Result<String, String> {
    let parts = |parts: &[Fragment]| {
        parts
            .iter()
            .map(|p| fragment(p, refs))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let signature = parts(&def.signature);
    let clauses = def
        .clauses
        .iter()
        .map(|p| fragment(p, refs))
        .collect::<Vec<_>>();
    let alias = def.type_alias.as_ref().map(|p| fragment(p, refs));
    let mut body = String::new();
    let first_indent = def
        .inline_body_indent()
        .or_else(|| def.body.first().map(|p| p.start))
        .unwrap_or(0);
    for (i, part) in def.body.iter().enumerate() {
        let indent = if i == 0 {
            0
        } else {
            part.start.saturating_sub(first_indent)
        };
        body.push_str(&" ".repeat(indent));
        body.push_str(&fragment(part, refs));
        body.push('\n');
    }
    // Token boundaries and relative line indentation can affect parsing.
    // Scan the full body so multiline text tokens retain their contents.
    let mut line = None;
    let mut previous = None;
    let body = compound_symbols(&body, source::scan(&body).tokens)
        .into_iter()
        .filter(|t| !matches!(t.kind, source::Kind::Comment | source::Kind::Doc))
        .map(|t| {
            let indent = if line == Some(t.line) {
                None
            } else {
                Some(t.column)
            };
            let signed = t.kind == source::Kind::Number && previous == Some(t.span.start);
            line = Some(t.line);
            let text = &body[t.span.clone()];
            previous = matches!(text, "-" | "−").then_some(t.span.end);
            (indent, signed, text)
        })
        .collect::<Vec<_>>();
    hash(
        "tessera semantic declaration form v1",
        &(
            def.public,
            def.no_suspend.is_some(),
            def.parameters
                .as_ref()
                .map(|ps| ps.iter().map(|p| &p.text).collect::<Vec<_>>()),
            tokens(&signature),
            clauses.iter().map(|p| tokens(p)).collect::<Vec<_>>(),
            def.effects
                .as_ref()
                .map(|xs| xs.iter().map(|p| &p.text).collect::<Vec<_>>()),
            body,
            alias.as_deref().map(tokens),
            def.variant.as_ref().map(|v| {
                let cases = v
                    .cases
                    .iter()
                    .map(|case| (&case.name.text, parts(&case.payload)))
                    .collect::<Vec<_>>();
                (v.opaque, &v.parameters, cases)
            }),
            def.codec.as_ref().map(|c| c.version),
        ),
    )
}

pub(super) fn renames(a: &Inventory<'_>, b: &Inventory<'_>) -> Vec<Rename> {
    type Key<'a> = (
        &'a [String],
        &'a Path,
        &'a str,
        Vec<(&'static str, &'a DefinitionId)>,
    );
    fn candidates<'a>(
        from: &'a Inventory<'_>,
        to: &Inventory<'_>,
    ) -> BTreeMap<Key<'a>, Vec<&'a DefinitionId>> {
        let mut results = BTreeMap::<_, Vec<_>>::new();
        for (id, declaration) in &from.declarations {
            if declaration.executable && !to.declarations.contains_key(id) {
                let links = declaration
                    .links
                    .iter()
                    .map(|r| (r.kind, &r.target))
                    .collect();
                let key = (
                    id.package.as_slice(),
                    id.file.as_path(),
                    declaration.form.as_str(),
                    links,
                );
                results.entry(key).or_default().push(id);
            }
        }
        results
    }
    let added = candidates(b, a);
    candidates(a, b)
        .into_iter()
        .filter_map(|(key, old)| {
            let [before] = old.as_slice() else {
                return None;
            };
            let [after] = added.get(&key)?.as_slice() else {
                return None;
            };
            Some(Rename {
                before: (*before).clone(),
                after: (*after).clone(),
                basis: "unique_same_module_form_and_dependencies",
            })
        })
        .collect()
}
