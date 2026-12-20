use super::{
    Fragment, Linked, Project, Reference, Target, TestCase, TestDeclaration, TestDeclarationId,
    stdlib,
};
use crate::{
    composite::scalars,
    parser::TestHelper,
    source,
    testing::{Program, property::Generators},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
};

impl Project {
    pub(crate) fn compile_native(
        &self,
        case: &TestCase,
        property: Option<&Generators<'_>>,
    ) -> Result<(Linked, Program), String> {
        self.compile_native_with_coverage(case, property, false)
    }

    pub(crate) fn compile_native_with_coverage(
        &self,
        case: &TestCase,
        property: Option<&Generators<'_>>,
        coverage: bool,
    ) -> Result<(Linked, Program), String> {
        let file = &case.file;
        let test = self.native_declaration(case);
        let (prefix, ids) = self.test_names(case, test);
        let mut linked = Linked::default();
        let mut metadata = BTreeMap::new();
        for (target, id) in &ids {
            let def = self.definition(target).unwrap();
            if def.is_type_declaration() {
                return Err("nominal constructors are unsupported by the native test graph".into());
            }
            let file = &target.module;
            let declaration = format!(
                "{}:line {}: {}",
                file.display(),
                def.name.line + 1,
                def.name.text
            );
            let signature = def.vector_signature()?;
            if signature.is_some() {
                self.link_definition(file, def)?;
            }
            let unsupported = if def.is_hole() {
                Some(format!("{declaration} has no implementation (← ?)"))
            } else if !def.signature.is_empty() && signature.is_none() {
                Some(format!(
                    "{declaration} uses a signature unsupported by the native test graph"
                ))
            } else {
                None
            };
            let start = linked.lines() + 1;
            let mut contracts = Vec::new();
            if unsupported.is_none() {
                for (site, text) in def.clauses.iter().zip(def.predicates(None)?) {
                    linked.push(file, site, "# test contract");
                    contracts.push((linked.lines(), text));
                }
            }
            let parameters = def.parameters.as_ref().map_or_else(String::new, |params| {
                format!(
                    "({})",
                    params
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
            linked.push(file, &def.name, &format!("{id}{parameters} ←"));
            for part in &def.body {
                push_fragment(
                    &mut linked,
                    file,
                    part,
                    &self.files[file].references[&def.name.text],
                    &ids,
                    None,
                );
            }
            metadata.insert(
                id.clone(),
                TestHelper {
                    origin: start..=linked.lines(),
                    contracts,
                    typed_vector: signature.is_some(),
                    unsupported,
                },
            );
        }
        linked.push(file, &test.header, &format!("{prefix} ←"));
        push_case(&mut linked, case, test, &ids, property.is_some(), false);
        let program = crate::parser::lower_test(&linked.source, &metadata, property, coverage)
            .map_err(|error| test_diagnostic(&linked, &ids, error))?;
        Ok((linked, program))
    }

    pub(crate) fn compile_integration(
        &self,
        case: &TestCase,
    ) -> Result<(Linked, scalars::Plan), String> {
        let test = self.native_declaration(case);
        let (prefix, ids) = self.test_names(case, test);
        let mut linked = Linked::default();
        linked.package_grants = self.provider_restrictions(ids.keys());
        linked.push(&case.file, &test.header, &format!("{prefix} : () → Unit"));
        for (target, id) in &ids {
            let def = self.definition(target).unwrap();
            let file = &target.module;
            if let Some(op) = stdlib::host_op(file, def.name.text.as_str()) {
                linked.hosts.insert(id.clone(), op);
                continue;
            }
            let location = super::resolve::location(file, &def.name);
            if def.is_type_declaration() {
                return Err(format!(
                    "{location}: nominal constructors are unsupported by integration tests"
                ));
            }
            if def.is_hole() {
                return Err(format!(
                    "{location}: {} has no implementation (← ?)",
                    def.name.text
                ));
            }
            if !def.signature.is_empty() || def.spec.is_some() {
                return Err(format!(
                    "{location}: integration helpers must be unannotated and have no contracts"
                ));
            }
            let parameters = def.parameters.as_ref().map_or_else(String::new, |params| {
                format!(
                    "({})",
                    params
                        .iter()
                        .map(|p| p.text.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
            linked.push(file, &def.name, &format!("{id}{parameters} ←"));
            for part in &def.body {
                push_fragment(
                    &mut linked,
                    file,
                    part,
                    &self.files[file].references[&def.name.text],
                    &ids,
                    None,
                );
            }
        }
        linked.push(&case.file, &test.header, &format!("{prefix}() ←"));
        push_case(&mut linked, case, test, &ids, false, true);
        let plan = scalars::Plan::parse_integration(&linked.source, &linked.hosts)
            .map_err(|error| test_diagnostic(&linked, &ids, error))?;
        Ok((linked, plan))
    }

    fn test_names(
        &self,
        case: &TestCase,
        test: &TestDeclaration,
    ) -> (String, BTreeMap<Target, String>) {
        let mut reachable = BTreeSet::new();
        for target in case
            .references
            .iter()
            .map(|r| &r.target)
            .chain(case.target.iter())
        {
            if stdlib::test_intrinsic(target).is_none() {
                reachable.extend(self.reachable(target));
            }
        }
        let mut prefix = "tesTest".to_owned();
        while self
            .files
            .values()
            .flat_map(|file| &file.module.definitions)
            .flat_map(|def| def.parameters.iter().flatten().chain(&def.body))
            .chain(&test.body)
            .chain(
                test.rows
                    .iter()
                    .flat_map(|row| [&row.arguments, &row.expected]),
            )
            .any(|fragment| fragment.text.contains(&prefix))
        {
            prefix.push('_');
        }
        let ids = reachable
            .into_iter()
            .enumerate()
            .map(|(i, target)| (target, format!("{prefix}{i}")))
            .collect();
        (prefix, ids)
    }

    pub(crate) fn native_declaration(&self, case: &TestCase) -> &TestDeclaration {
        self.files[&case.file]
            .module
            .tests
            .iter()
            .find(|test| test.id == case.id.declaration)
            .unwrap()
    }
}

fn test_diagnostic(linked: &Linked, ids: &BTreeMap<Target, String>, error: String) -> String {
    let mut error = linked.diagnostic(error);
    for (target, id) in ids.iter().rev() {
        error = error.replace(id, target.definition.as_deref().unwrap());
    }
    error
}

fn push_case(
    linked: &mut Linked,
    case: &TestCase,
    test: &TestDeclaration,
    ids: &BTreeMap<Target, String>,
    property: bool,
    integration: bool,
) {
    let file = &case.file;
    if let TestDeclarationId::Table(name) = &test.id {
        let row = test
            .rows
            .iter()
            .find(|row| Some(&row.id) == case.id.row.as_ref())
            .unwrap();
        let callable = case.target.as_ref().map_or(name.as_str(), |t| {
            stdlib::test_intrinsic(t).unwrap_or_else(|| ids[t].as_str())
        });
        linked.push(file, &row.arguments, &format!("  assert {callable}("));
        let arguments = argument_tail(&row.arguments.text);
        push_fragment(
            linked,
            file,
            &row.arguments,
            &case.references,
            ids,
            arguments,
        );
        // A scalar expected expression may contain lower-precedence boolean
        // operators or a pipeline. Compare its result, not an outer condition.
        linked.push(
            file,
            &row.arguments,
            if integration { "  ) = (" } else { "  ) =" },
        );
        push_fragment(linked, file, &row.expected, &case.references, ids, None);
        if integration {
            linked.push(file, &row.expected, "  )");
        }
    } else {
        let start = usize::from(property);
        for part in &test.body[start..] {
            push_fragment(linked, file, part, &case.references, ids, None);
        }
    }
}

// An outer parenthesized list uses call syntax. Keep its contents (including
// the trailing comma) untouched so a single tuple stays a single argument.
fn argument_tail(text: &str) -> Option<Range<usize>> {
    let scan = source::scan(text);
    let first = scan.tokens.first()?;
    let last = scan.tokens.last()?;
    if &text[first.span.clone()] != "(" || &text[last.span.clone()] != ")" {
        return None;
    }
    let mut depth = 1;
    for token in &scan.tokens[1..scan.tokens.len() - 1] {
        match &text[token.span.clone()] {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return None;
        }
    }
    Some(first.span.end..last.span.start)
}

fn push_fragment(
    linked: &mut Linked,
    file: &Path,
    part: &Fragment,
    refs: &[Reference],
    ids: &BTreeMap<Target, String>,
    keep: Option<Range<usize>>,
) {
    let keep = keep.unwrap_or(0..part.text.len());
    let mut bytes = 0;
    for (i, raw) in part.text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let range = keep.start.max(bytes)..keep.end.min(bytes + line.len());
        let offset = bytes;
        bytes += raw.len();
        if range.is_empty() {
            continue;
        }
        let relative = range.start - offset..range.end - offset;
        let start = if i == 0 { part.start } else { 0 };
        let site = Fragment {
            text: line[relative.clone()].to_owned(),
            line: part.line + i,
            start: start + relative.start,
            end: start + relative.end,
        };
        linked.push_body(file, &site, refs, |target| {
            stdlib::test_intrinsic(target).unwrap_or_else(|| ids[target].as_str())
        });
    }
}
