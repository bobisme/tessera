use super::{
    Definition, Fragment, Linked, Project, Reference, Target, TestCase, TestDeclaration,
    TestDeclarationId, stdlib,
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
        let test = self.native_declaration(case);
        let mut reachable = BTreeSet::new();
        for target in case
            .references
            .iter()
            .map(|r| &r.target)
            .chain(&case.target)
        {
            if let Some(name) = stdlib::test_intrinsic(target) {
                return Err(format!(
                    "{}: std.test.{name} is unavailable in a test that uses text, variants, typed helpers or providers",
                    super::resolve::location(&case.file, &case.site),
                ));
            }
            reachable.extend(self.reachable(target));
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
            case,
            test,
        };
        let linked = self.lower_mode(start, reachable, false, false, false, Some(&entry))?;
        let plan = scalars::Plan::parse_integration(
            &linked.source,
            &linked.hosts,
            linked.linked_types.as_ref().unwrap(),
        )
        .map_err(|error| linked.diagnostic(error))?;
        Ok((linked, plan))
    }

    /// Compile a unit case for the interpreter that `run` uses, which handles
    /// text, variants, records and typed helpers. Unit cases stay pure.
    pub(crate) fn compile_values(
        &self,
        case: &TestCase,
    ) -> Result<(Linked, scalars::Plan), String> {
        let (linked, plan) = self.compile_integration(case)?;
        if let Some(capability) = plan.replay_capabilities().next() {
            return Err(format!(
                "{}: a unit test cannot use {}; move it to tests/integration",
                super::resolve::location(&case.file, &case.site),
                capability.name()
            ));
        }
        Ok((linked, plan))
    }

    /// Whether a case uses text or typed code, so that the interpreter's
    /// error explains more than the integer-vector graph's refusal.
    pub(crate) fn needs_values(&self, case: &TestCase) -> bool {
        let test = self.native_declaration(case);
        let quoted = |part: &Fragment| part.text.contains(['"', '\'']);
        test.body.iter().any(quoted)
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

/// A test case as the entry of a linked scalar program.
pub(super) struct TestEntry<'a> {
    pub definition: Definition,
    case: &'a TestCase,
    test: &'a TestDeclaration,
}

impl TestEntry<'_> {
    pub fn mentions(&self, name: &str) -> bool {
        self.test
            .body
            .iter()
            .chain(
                self.test
                    .rows
                    .iter()
                    .flat_map(|row| [&row.arguments, &row.expected]),
            )
            .any(|part| part.text.contains(name))
    }

    pub fn push_body<'a>(&self, out: &mut Linked, name: impl Fn(&Target) -> &'a str + Copy) {
        push_case(out, self.case, self.test, name, false, true);
    }
}

fn test_definition(test: &TestDeclaration) -> Definition {
    let at = |text: &str| Fragment {
        text: text.into(),
        ..test.header.clone()
    };
    Definition {
        public: false,
        name: at(&test.header.text),
        parameters: Some(vec![]),
        docs: vec![],
        signature: vec![at(": () → Unit")],
        effects: None,
        no_suspend: None,
        spec: None,
        clauses: vec![],
        arrow: at("←"),
        body: vec![],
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
                linked.push_indented_body(file, part, part.start, &case.references, name_for);
            } else {
                push_fragment(linked, file, part, &case.references, name_for, None);
            }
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
