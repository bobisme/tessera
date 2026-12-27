use super::resolve::ReferenceError;
use super::{
    Definition, Fragment, Project, Reference, Resolved, Target, resolve::location, stdlib,
};
use crate::composite::scalars::{self, Kind, Nominal, NominalInfo, TypeNames};
use crate::{products, source};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Debug, Serialize)]
pub struct Variant {
    pub opaque: bool,
    pub parameters: Vec<String>,
    pub cases: Vec<Case>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Case {
    pub name: Fragment,
    pub payload: Vec<Fragment>,
}

fn fragment(owner: &Fragment, text: &str) -> Fragment {
    let start = text.as_ptr() as usize - owner.text.as_ptr() as usize;
    owner.part(start..start + text.len())
}

pub(crate) fn type_application_head(name: &str) -> bool {
    matches!(
        name,
        "Array"
            | "ErrorSet"
            | "Map"
            | "Matrix"
            | "Option"
            | "Result"
            | "Secret"
            | "Seq"
            | "Set"
            | "Stream"
            | "Vec"
    )
}

pub(super) fn parse(
    body: &Fragment,
    declared: bool,
    opaque: bool,
    parameters: Vec<String>,
) -> Result<Option<Variant>, String> {
    let parts = products::split(&body.text, '|').collect::<Vec<_>>();
    // A bare name remains a transparent alias. Write Case() for a
    // single nullary constructor.
    if parts.len() == 1 && !declared {
        let name = &parts[0][..source::name_len(parts[0])];
        let rest = &parts[0][name.len()..];
        // Type applications such as `Seq (Secret String)` are aliases.
        let application = rest.starts_with(char::is_whitespace) && type_application_head(name);
        if !name.starts_with(char::is_uppercase)
            || !rest.trim_start().starts_with('(')
            || application
        {
            return Ok(None);
        }
    }
    let mut cases = Vec::<Case>::new();
    for part in parts {
        let name = &part[..source::name_len(part)];
        if !source::identifier(name) || !name.starts_with(char::is_uppercase) {
            return Err(format!("expected a constructor name, got '{part}'"));
        }
        if cases.iter().any(|case| case.name.text == name) {
            return Err(format!("duplicate constructor '{name}'"));
        }
        let rest = part[name.len()..].trim();
        let payload = if rest.is_empty() {
            vec![]
        } else {
            let args = rest
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .ok_or("expected constructor payload types in parentheses")?;
            if args.trim().is_empty() {
                vec![]
            } else {
                products::split(args, ',')
                    .map(|arg| {
                        products::parse_type_with_unit(arg, true)?;
                        Ok(fragment(body, arg))
                    })
                    .collect::<Result<_, String>>()?
            }
        };
        cases.push(Case {
            name: fragment(body, name),
            payload,
        });
    }
    Ok(Some(Variant {
        opaque,
        parameters,
        cases,
    }))
}

impl Definition {
    pub fn is_type_declaration(&self) -> bool {
        self.type_alias.is_some() || self.constructor_of.is_some()
    }

    pub(super) fn type_parts(&self) -> impl Iterator<Item = &Fragment> {
        self.type_alias
            .iter()
            .filter(|_| self.variant.is_none())
            .chain(
                self.variant
                    .iter()
                    .flat_map(|v| &v.cases)
                    .flat_map(|c| &c.payload),
            )
    }
}

#[derive(Default)]
pub(crate) struct LinkedTypes {
    pub names: TypeNames,
    pub constructors: BTreeMap<String, Constructor>,
    pub helpers: BTreeMap<String, scalars::symbolic::Helper>,
    pub arrays: BTreeMap<String, std::sync::Arc<crate::composite::arrays::ArrayCall>>,
    /// Functions of recursive groups, by linked name.
    pub recursive: BTreeMap<String, std::sync::Arc<scalars::recursion::Function>>,
    /// The recursive functions that a plan compiled from these types keeps.
    pub owned: Vec<std::sync::Arc<scalars::recursion::Function>>,
    /// The entry is a recursive function, which compares its result with the
    /// declared type where it returns, as an expanded call does.
    pub returns: bool,
    pub cases: BTreeMap<Nominal, Vec<Constructor>>,
    pub owners: BTreeMap<String, std::path::PathBuf>,
    pub scalar_contracts: std::collections::BTreeSet<String>,
    pub origin_sites: BTreeMap<usize, crate::SourceSpan>,
    /// The line of the source for each line of the linked text.
    pub lines: Vec<usize>,
    /// The types stated in bodies, by line and column in the linked text.
    pub local_types: BTreeMap<(usize, usize), super::local_types::LinkedType>,
    /// Set for a program that is checked and never runs.
    pub bodies: Option<TestBodies>,
}

/// The bodies of several tests, one after the other in one entry.
#[derive(Default)]
pub(crate) struct TestBodies {
    /// The line in the linked text where each of them begins.
    pub starts: std::collections::BTreeSet<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Constructor {
    pub nominal: Nominal,
    pub case: String,
    pub payload: Vec<String>,
    pub parameters: Vec<String>,
    pub checked_payload: Vec<Kind>,
}

impl Project {
    pub(super) fn variant_cases(
        &self,
        target: &Target,
        id: &Nominal,
        names: &BTreeMap<Target, String>,
    ) -> Result<Vec<Constructor>, String> {
        let variant = self.definition(target).unwrap().variant.as_ref().unwrap();
        variant
            .cases
            .iter()
            .map(|case| {
                Ok(Constructor {
                    nominal: id.clone(),
                    case: case.name.text.clone(),
                    parameters: variant.parameters.clone(),
                    checked_payload: vec![],
                    payload: case
                        .payload
                        .iter()
                        .map(|part| self.expand_part(&target.module, part, 0, names))
                        .collect::<Result<_, _>>()?,
                })
            })
            .collect()
    }

    pub(super) fn uses_nominal_types(
        &self,
        reachable: &BTreeSet<Target>,
        names: &BTreeMap<Target, String>,
    ) -> Result<bool, String> {
        if names.is_empty() {
            return Ok(false);
        }
        for target in reachable {
            let def = self
                .definition(target)
                .ok_or("missing resolved definition")?;
            if def.is_type_declaration() {
                return Ok(true);
            }
            let expanded = self.with_linked_signature(&target.module, def, names)?;
            if expanded.signature != self.with_expanded_signature(&target.module, def)?.signature {
                return Ok(true);
            }
            for stated in &def.local_types {
                let expand = |names| self.expand_part(&target.module, &stated.ty, 0, names);
                if expand(names)? != expand(&BTreeMap::new())? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn validate_public_scalar_boundaries(&self, file: &Path) -> Result<(), String> {
        // A signature cannot be generic, so `std.task.bracket` cannot have one
        // (bn-3oksx).
        if super::in_library(file) {
            return Ok(());
        }
        let names = self.nominal_names();
        for def in &self.files[file].module.definitions {
            if def.public && !def.is_type_declaration() && def.signature.is_empty() {
                let target = Target {
                    module: file.to_owned(),
                    definition: Some(def.name.text.clone()),
                };
                let reachable = self.reachable(&target);
                let reason = if self.uses_nominal_types(&reachable, &names)? {
                    "nominal variants"
                } else if self.uses_secret_types(&reachable)? {
                    "Secret types"
                } else {
                    continue;
                };
                return Err(format!(
                    "{}: public declaration '{}' using {reason} requires an explicit signature",
                    location(file, &def.name),
                    def.name.text
                ));
            }
        }
        Ok(())
    }

    pub(super) fn constructor<'a>(
        &'a self,
        resolved: &'a Resolved,
        target: &Target,
    ) -> Option<(&'a Definition, &'a Case)> {
        let file = if target.module == resolved.module.file {
            resolved
        } else {
            self.files.get(&target.module)?
        };
        let lookup = |name: &str| file.module.definitions.iter().find(|d| d.name.text == name);
        let name = target.definition.as_deref()?;
        let def = lookup(name)?;
        let owner = match &def.constructor_of {
            Some(owner) => lookup(owner)?,
            None => def,
        };
        Some((
            owner,
            owner
                .variant
                .as_ref()?
                .cases
                .iter()
                .find(|c| c.name.text == name)?,
        ))
    }

    pub(super) fn value_reference(
        &self,
        resolved: &Resolved,
        path: &[Fragment],
    ) -> Result<Option<Reference>, ReferenceError> {
        let reference = self.resolve_reference(resolved, path)?;
        if let Some(r) = &reference
            && let Some((owner, _)) = self.constructor(resolved, &r.target)
            && owner.variant.as_ref().unwrap().opaque
            && r.target.module != resolved.module.file
        {
            return Err(ReferenceError {
                line: r.site.line + 1,
                private: true,
                message: format!(
                    "{}: constructor '{}' of opaque type '{}' is private",
                    location(&resolved.module.file, &r.site),
                    r.site.text,
                    owner.name.text
                ),
            });
        }
        Ok(reference)
    }

    pub(super) fn nominal_names(&self) -> BTreeMap<Target, String> {
        let mut prefix = String::from("tesNominal");
        while self
            .files
            .values()
            .flat_map(|m| &m.module.definitions)
            .any(|d| {
                d.signature
                    .iter()
                    .chain(d.type_parts())
                    .any(|p| p.text.contains(&prefix))
            })
        {
            prefix.push('_');
        }
        // Count the types of standard modules that are not loaded, so that a
        // type keeps its name whichever modules a program imports.
        let mut deferred: BTreeMap<_, _> = self
            .deferred_std()
            .map(|file| {
                let types = stdlib::nominal_types(&file);
                (file, types)
            })
            .collect();
        let mut index = 0;
        let mut names = BTreeMap::new();
        for (file, resolved) in &self.files {
            while let Some(first) = deferred.first_entry().filter(|e| e.key() < file) {
                index += first.remove();
            }
            for def in &resolved.module.definitions {
                if def.variant.is_some() {
                    let target = Target {
                        module: file.clone(),
                        definition: Some(def.name.text.clone()),
                    };
                    names.insert(target, format!("{prefix}{index}"));
                    index += 1;
                }
            }
        }
        names
    }

    pub(super) fn nominal(&self, target: &Target) -> Nominal {
        let variant = self.definition(target).unwrap().variant.as_ref().unwrap();
        NominalInfo {
            module: target.module.clone(),
            name: target.definition.clone().unwrap(),
            snapshot: *self.files[&target.module].snapshot.as_bytes(),
            opaque: variant.opaque,
            secret: false,
            key: true,
            arity: variant.parameters.len(),
        }
        .into()
    }

    pub(super) fn classified_nominals(
        &self,
        names: &BTreeMap<Target, String>,
    ) -> Result<BTreeMap<String, Nominal>, String> {
        let mut types: BTreeMap<_, _> = names
            .iter()
            .map(|(target, name)| (name.clone(), self.nominal(target)))
            .collect();
        let ids: BTreeSet<_> = names.values().map(String::as_str).collect();
        let mut parents = BTreeMap::<&str, Vec<&str>>::new();
        let mut work = Vec::new();
        let mut not_keys = Vec::new();
        for (target, name) in names {
            let def = self
                .definition(target)
                .ok_or("missing nominal definition")?;
            for part in def.type_parts() {
                let payload = self.expand_part(&target.module, part, 0, names)?;
                for dependency in scalars::type_names(&payload) {
                    let parameters = &def.variant.as_ref().unwrap().parameters;
                    if !scalars::is_key_type_name(dependency)
                        && !ids.contains(dependency)
                        && !parameters.iter().any(|name| name == dependency)
                    {
                        not_keys.push(name.as_str());
                    }
                    if scalars::is_secret_type_name(dependency) {
                        work.push(name.as_str());
                    } else if let Some(&id) = ids.get(dependency) {
                        parents.entry(id).or_default().push(name);
                    }
                }
            }
        }
        // Propagate backwards so recursively defined variants are marked
        // through every path, including cycles through collection values.
        let containing = |mut work: Vec<_>| {
            let mut found = BTreeSet::new();
            while let Some(name) = work.pop() {
                if found.insert(name) {
                    work.extend(parents.get(name).into_iter().flatten().copied());
                }
            }
            found
        };
        for name in containing(work) {
            types.get_mut(name).unwrap().mark_secret();
        }
        for name in containing(not_keys) {
            types.get_mut(name).unwrap().mark_not_key();
        }
        Ok(types)
    }

    pub(super) fn validate_variant_payloads(&self, file: &Path) -> Result<(), String> {
        let defs = &self.files[file].module.definitions;
        if !defs.iter().any(|d| d.variant.is_some()) {
            return Ok(());
        }
        let bindings = self.nominal_names();
        let classified = self.classified_nominals(&bindings)?;
        let names = bindings
            .iter()
            .map(|(target, name)| {
                let mut id = self.nominal(target);
                if !classified[name].key {
                    id.mark_not_key();
                }
                (name.clone(), id)
            })
            .collect();
        for def in defs.iter().filter(|d| d.variant.is_some()) {
            let parameters = &def.variant.as_ref().unwrap().parameters;
            for part in def.type_parts() {
                let ty = self.expand_part(file, part, 0, &bindings)?;
                scalars::validate_payload(&ty, &names, parameters).map_err(|error| {
                    format!(
                        "{}: invalid constructor payload type '{}': {error}",
                        location(file, part),
                        part.text
                    )
                })?;
            }
        }
        Ok(())
    }

    pub(super) fn validate_variant_cycles(&self, file: &Path) -> Result<(), String> {
        let resolved = &self.files[file];
        if !resolved
            .module
            .definitions
            .iter()
            .any(|d| d.variant.is_some())
        {
            return Ok(());
        }
        // A type may hold itself anywhere as long as some value of it is finite.
        // Cycles made only of aliases are checked by the resolver.
        let mut needs = BTreeMap::new();
        for def in &resolved.module.definitions {
            let need = |part: &Fragment| {
                let layout = products::parse_type_with_unit(&part.text, true)?;
                self.need(resolved, part, layout)
            };
            let need = match &def.variant {
                Some(variant) => Need::Any(
                    variant
                        .cases
                        .iter()
                        .map(|case| {
                            let parts = case.payload.iter().map(need);
                            Ok(Need::All(parts.collect::<Result<_, String>>()?))
                        })
                        .collect::<Result<_, String>>()?,
                ),
                None => Need::All(def.type_parts().map(need).collect::<Result<_, _>>()?),
            };
            needs.insert(def.name.text.clone(), (need, def));
        }
        let mut finite = BTreeSet::new();
        loop {
            let before = finite.len();
            for (name, (need, _)) in &needs {
                if need.met(&finite) {
                    finite.insert(name.clone());
                }
            }
            if finite.len() == before {
                break;
            }
        }
        let endless = needs
            .values()
            .find(|(_, def)| def.variant.is_some() && !finite.contains(&def.name.text));
        if let Some((_, def)) = endless {
            return Err(format!(
                "{}: every value of type '{}' would contain another one without end; add a case that does not hold a '{}'",
                location(file, &def.name),
                def.name.text,
                def.name.text
            ));
        }
        Ok(())
    }

    /// What a value of the type must contain.
    fn need(
        &self,
        resolved: &Resolved,
        owner: &Fragment,
        layout: products::Layout<&str>,
    ) -> Result<Need, String> {
        let all = |items: Vec<products::Layout<&str>>| {
            let items = items.into_iter();
            let needs = items.map(|item| self.need(resolved, owner, item));
            Ok(Need::All(needs.collect::<Result<_, String>>()?))
        };
        let text = match layout {
            products::Layout::Tuple(items) => return all(items),
            products::Layout::Record(fields) => {
                return all(fields.into_iter().map(|(_, item)| item).collect());
            }
            products::Layout::Leaf(text) => text,
        };
        // Parsing `()` gives a `Unit` that is not a slice of the source.
        if !owner
            .text
            .as_bytes()
            .as_ptr_range()
            .contains(&text.as_ptr())
        {
            return Ok(Need::All(vec![]));
        }
        if let Some((head, tail)) = text.split_once(char::is_whitespace) {
            match head {
                // These have an empty value.
                "Seq" | "Map" | "Set" | "Option" => return Ok(Need::All(vec![])),
                "Result" => {
                    let sides = products::split_where(tail.trim(), char::is_whitespace)
                        .filter(|side| !side.is_empty())
                        .map(|side| {
                            let layout = products::parse_type_with_unit(side, true)?;
                            self.need(resolved, owner, layout)
                        });
                    return Ok(Need::Any(sides.collect::<Result<_, String>>()?));
                }
                _ => {}
            }
        }
        let mut needs = vec![];
        for path in super::aliases::type_paths(&fragment(owner, text)) {
            if resolved.bindings.contains_key(&path[0].text)
                && let Some(r) = self.resolve_reference(resolved, &path)?
                && r.target.module == resolved.module.file
            {
                needs.push(Need::Type(r.target.definition.unwrap()));
            }
        }
        Ok(Need::All(needs))
    }
}

enum Need {
    All(Vec<Need>),
    Any(Vec<Need>),
    Type(String),
}

impl Need {
    fn met(&self, finite: &BTreeSet<String>) -> bool {
        match self {
            Self::All(needs) => needs.iter().all(|need| need.met(finite)),
            Self::Any(needs) => needs.iter().any(|need| need.met(finite)),
            Self::Type(name) => finite.contains(name),
        }
    }
}
