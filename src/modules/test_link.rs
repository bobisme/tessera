use super::{
    Definition, Fragment, Linked, Project, Reference, Target, TestCase, TestDeclaration,
    TestDeclarationId, stdlib,
};
#[cfg(not(feature = "evaluator"))]
use crate::native_build::{Bench, BenchRefused};
use crate::{
    composite::{CpuArtifact, scalars},
    parser::{EntryBody, TestHelper},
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
        if self.states_local_types(test, ids.keys()) {
            return Err("types inside a body need the interpreter".into());
        }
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
                    |target| ids[target].as_str(),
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
        push_case(
            &mut linked,
            case,
            test,
            |target| ids[target].as_str(),
            property.is_some(),
            false,
        );
        let program = crate::parser::lower_test(&linked.source, &metadata, property, coverage)
            .map_err(|error| test_diagnostic(&linked, &ids, error))?;
        Ok((linked, program))
    }

    pub(crate) fn compile_integration(
        &self,
        case: &TestCase,
    ) -> Result<(Linked, scalars::Plan), String> {
        self.compile_scalars(case, false)
    }

    fn compile_scalars(
        &self,
        case: &TestCase,
        requirements_only: bool,
    ) -> Result<(Linked, scalars::Plan), String> {
        let test = self.native_declaration(case);
        let mut reachable = BTreeSet::new();
        for target in case
            .references
            .iter()
            .map(|r| &r.target)
            .chain(&case.target)
        {
            if stdlib::test_intrinsic(target).is_none() {
                reachable.extend(self.reachable(target));
            }
        }
        for target in &reachable {
            let def = self.definition(target).unwrap();
            if def.is_hole() && !self.has_host_provider(target) {
                return Err(format!(
                    "{}: {} has no implementation (← ?)",
                    super::resolve::location(&target.module, &def.name),
                    def.name.text
                ));
            }
        }
        let start = Target {
            module: case.file.clone(),
            // Not a name, so it cannot collide with a definition.
            definition: Some("test case".into()),
        };
        let entry = TestEntry {
            definition: test_definition(test),
            cases: vec![(case, test)],
            requirements_only,
            types_only: false,
        };
        let linked = self.lower_mode(
            start,
            reachable,
            false,
            false,
            super::link::EntryAs::Declared,
            Some(&entry),
        )?;
        let plan = scalars::Plan::parse_integration(
            &linked.source,
            &linked.hosts,
            linked.linked_types.as_ref().unwrap(),
            if matches!(test.id, TestDeclarationId::Bench(_)) {
                EntryBody::Bench
            } else {
                EntryBody::Test
            },
        )
        .map_err(|error| linked.diagnostic(error))?;
        Ok((linked, plan))
    }

    /// Whether the types in the bodies of all these cases are right, as one
    /// program in which a helper with a full signature is not expanded. `false`
    /// says nothing about any one of them. The cases are of one file, and their
    /// bodies begin in the same column.
    pub(crate) fn bodies_fit(&self, cases: &[&TestCase]) -> bool {
        let cases: Vec<_> = cases
            .iter()
            .map(|case| (*case, self.native_declaration(case)))
            .collect();
        let Some(&(first, test)) = cases.first() else {
            return true;
        };
        let used = cases.iter().flat_map(|(case, _)| {
            let references = case.references.iter().map(|r| &r.target);
            references.chain(&case.target)
        });
        let used: BTreeSet<_> = used
            .filter(|target| stdlib::test_intrinsic(target).is_none())
            .collect();
        let reachable: BTreeSet<_> = used.iter().flat_map(|t| self.reachable(t)).collect();
        // A unit test cannot use a provider, and a helper that is not expanded
        // does not show that it does.
        if reachable.iter().any(|target| {
            super::link::host_op(target).is_some_and(|op| op.capability().is_some())
                || self.definition(target).is_some_and(Definition::is_hole)
        }) {
            return false;
        }
        let start = Target {
            module: first.file.clone(),
            definition: Some("test case".into()),
        };
        let mut definition = test_definition(test);
        definition.local_types = cases
            .iter()
            .flat_map(|(_, test)| test.local_types.clone())
            .collect();
        let bench = matches!(test.id, TestDeclarationId::Bench(_));
        let entry = TestEntry {
            definition,
            cases,
            requirements_only: false,
            types_only: true,
        };
        let declared = super::link::EntryAs::Declared;
        self.lower_mode(start, reachable, false, false, declared, Some(&entry))
            .is_ok_and(|linked| {
                let types = linked.linked_types.as_ref().unwrap();
                let entry = if bench {
                    EntryBody::Bench
                } else {
                    EntryBody::Test
                };
                scalars::Plan::parse_integration(&linked.source, &linked.hosts, types, entry)
                    .is_ok_and(|plan| plan.replay_capabilities().next().is_none())
            })
    }

    /// Compile a unit case for the interpreter that `run` uses, which handles
    /// text, variants, records and typed helpers. Unit cases stay pure.
    /// A property takes its drawn values as arguments.
    pub(crate) fn compile_values(
        &self,
        case: &TestCase,
        requirements_only: bool,
    ) -> Result<(Linked, scalars::Plan), String> {
        let (linked, plan) = self.compile_scalars(case, requirements_only)?;
        if let Some(capability) = plan.replay_capabilities().next() {
            return Err(format!(
                "{}: {}",
                super::resolve::location(&case.file, &case.site),
                if matches!(case.id.declaration, TestDeclarationId::Bench(_)) {
                    format!("a bench cannot use {}", capability.name())
                } else {
                    format!(
                        "a unit test cannot use {}; move it to tests/integration",
                        capability.name()
                    )
                }
            ));
        }
        Ok((linked, plan))
    }

    /// A native program that times a benchmark's last line.
    pub(crate) fn compile_bench(&self, case: &TestCase) -> Result<CpuArtifact, String> {
        let (linked, plan) = self.compile_values(case, false)?;
        plan.linked_rust(&linked).map_err(|error| {
            format!(
                "{}: {error}",
                super::resolve::location(&case.file, &case.site)
            )
        })
    }

    /// The same for a native backend. `source` is the package as the user named
    /// it.
    #[cfg(not(feature = "evaluator"))]
    pub(crate) fn lower_bench(
        &self,
        case: &TestCase,
        source: &str,
    ) -> Result<Result<Bench, BenchRefused>, String> {
        let (linked, setup) = self.compile_values(case, false)?;
        // Each function is lowered from a plan of its own.
        let (_, measured) = self.compile_values(case, false)?;
        Bench::lower(linked, setup, measured, source)
    }

    /// Whether a case uses text or typed code, so that the interpreter's
    /// error explains more than the integer-vector graph's refusal.
    pub(crate) fn needs_values(&self, case: &TestCase) -> bool {
        let test = self.native_declaration(case);
        let quoted = |part: &Fragment| part.text.contains(['"', '\'']);
        let reachable = self.test_names(case, test).1;
        self.states_local_types(test, reachable.keys())
            || test.body.iter().any(quoted)
            || test
                .rows
                .iter()
                .any(|row| quoted(&row.arguments) || quoted(&row.expected))
            || case
                .references
                .iter()
                .map(|r| &r.target)
                .chain(&case.target)
                .flat_map(|target| self.reachable(target))
                .filter_map(|target| self.definition(&target))
                .any(|def| {
                    def.is_type_declaration()
                        || def.body.iter().any(quoted)
                        || !def.signature.is_empty()
                            && !matches!(def.vector_signature(), Ok(Some(_)))
                })
    }

    /// Whether a type stands in a body that a test runs. Only the interpreter
    /// checks those.
    fn states_local_types<'a>(
        &self,
        test: &TestDeclaration,
        mut targets: impl Iterator<Item = &'a Target>,
    ) -> bool {
        !test.local_types.is_empty()
            || targets.any(|target| {
                let def = self.definition(target);
                def.is_some_and(|def| !def.local_types.is_empty())
            })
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

/// A test case as the entry of a linked scalar program, or several of them that
/// are only checked.
pub(super) struct TestEntry<'a> {
    pub definition: Definition,
    cases: Vec<(&'a TestCase, &'a TestDeclaration)>,
    requirements_only: bool,
    types_only: bool,
}

impl TestEntry<'_> {
    /// What the cases name, for the permissions of packages.
    pub fn names(&self) -> (&Path, Vec<Reference>) {
        let tested = self.cases.iter().filter_map(|(case, _)| {
            let target = case.target.clone()?;
            Some(Reference {
                site: case.site.clone(),
                target,
                constant: false,
                through: case.through.clone(),
                edits: vec![],
            })
        });
        let named = self.cases.iter().flat_map(|(case, _)| case.references.iter());
        let names = tested.chain(named.cloned()).collect();
        (&self.cases[0].0.file, names)
    }

    pub fn mentions(&self, name: &str) -> bool {
        self.cases.iter().any(|(_, test)| {
            let rows = test.rows.iter();
            let rows = rows.flat_map(|row| [&row.arguments, &row.expected]);
            let mut parts = test.body.iter().chain(rows);
            parts.any(|part| part.text.contains(name))
        })
    }

    pub fn push_body<'a>(&self, out: &mut Linked, name: impl Fn(&Target) -> &'a str + Copy) {
        if self.types_only
            && let Some(types) = &mut out.linked_types
        {
            types.bodies = Some(Default::default());
        }
        if !self.requirements_only {
            for (case, test) in &self.cases {
                let start = out.lines() + 1;
                let types = out.linked_types.as_mut();
                if let Some(bodies) = types.and_then(|types| types.bodies.as_mut()) {
                    bodies.starts.insert(start);
                }
                let property = matches!(test.id, TestDeclarationId::Property(_));
                push_case(out, case, test, name, property, true);
            }
            return;
        }
        // Everything up to the first line that starts another statement.
        let (case, test) = self.cases[0];
        let body = &test.body[1..];
        let indent = body[0].start;
        for part in body.iter().take_while(|part| {
            part.start > indent || part.text.split_whitespace().next() == Some("requires")
        }) {
            push_statement(out, &case.file, part, &case.references, name);
        }
        out.push(
            &case.file,
            &body[0],
            &format!("{}assert true", " ".repeat(indent)),
        );
    }
}

/// The generators of a property become typed parameters.
fn test_definition(test: &TestDeclaration) -> Definition {
    let at = |text: &str| Fragment {
        text: text.into(),
        ..test.header.clone()
    };
    let signature = if test.generators.is_empty() {
        vec![at(": () → Unit")]
    } else {
        let types = test
            .generators
            .iter()
            .enumerate()
            .flat_map(|(i, g)| [at(if i == 0 { ":" } else { "×" }), g.ty.clone()]);
        types.chain([at("→ Unit")]).collect()
    };
    Definition {
        public: false,
        name: at(&test.header.text),
        parameters: Some(test.generators.iter().map(|g| g.name.clone()).collect()),
        constant: false,
        gives: 0,
        docs: vec![],
        signature,
        effects: None,
        no_suspend: None,
        spec: None,
        clauses: vec![],
        arrow: at("←"),
        body: vec![],
        local_types: test.local_types.clone(),
        type_alias: None,
        codec: None,
        variant: None,
        constructor_of: None,
    }
}

fn push_case<'a>(
    linked: &mut Linked,
    case: &TestCase,
    test: &TestDeclaration,
    name_for: impl Fn(&Target) -> &'a str + Copy,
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
            stdlib::test_intrinsic(t).unwrap_or_else(|| name_for(t))
        });
        linked.push(file, &row.arguments, &format!("  assert {callable}("));
        let arguments = argument_tail(&row.arguments.text);
        push_fragment(
            linked,
            file,
            &row.arguments,
            &case.references,
            name_for,
            arguments,
        );
        // A scalar expected expression may contain lower-precedence boolean
        // operators or a pipeline. Compare its result, not an outer condition.
        linked.push(
            file,
            &row.arguments,
            if integration { "  ) = (" } else { "  ) =" },
        );
        push_fragment(
            linked,
            file,
            &row.expected,
            &case.references,
            name_for,
            None,
        );
        if integration {
            linked.push(file, &row.expected, "  )");
        }
    } else {
        let start = usize::from(property);
        for part in &test.body[start..] {
            if integration {
                // Keep relative indentation, so match arms stay below their match.
                push_statement(linked, file, part, &case.references, name_for);
            } else {
                push_fragment(linked, file, part, &case.references, name_for, None);
            }
        }
    }
}

/// Push a statement, which can continue on more lines inside brackets, one
/// line at a time: names are resolved by their place in a line.
fn push_statement<'a>(
    linked: &mut Linked,
    file: &Path,
    part: &Fragment,
    refs: &[Reference],
    name_for: impl Fn(&Target) -> &'a str + Copy,
) {
    // A line break inside a text literal belongs to the text.
    let literals: Vec<_> = source::scan(&part.text)
        .tokens
        .into_iter()
        .filter(|token| token.kind == source::Kind::Text)
        .map(|token| token.span)
        .collect();
    let breaks = part.text.match_indices('\n').map(|(at, _)| at);
    let breaks = breaks.filter(|at| !literals.iter().any(|span| span.contains(at)));
    let mut start = 0;
    for end in breaks.chain([part.text.len()]).collect::<Vec<_>>() {
        let row = &part.text[start..end];
        let text = row.trim();
        if !text.is_empty() {
            let first = start + (row.len() - row.trim_start().len());
            let line = part.part(first..first + text.len());
            linked.push_indented_body(file, &line, line.start, refs, name_for);
        }
        start = end + 1;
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

fn push_fragment<'a>(
    linked: &mut Linked,
    file: &Path,
    part: &Fragment,
    refs: &[Reference],
    name_for: impl Fn(&Target) -> &'a str,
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
            stdlib::test_intrinsic(target).unwrap_or_else(|| name_for(target))
        });
    }
}
