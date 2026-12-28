//! Bounded, read-only projection over the resolver and static frontends.
use super::{Definition, Project, Target, Workspace, link::source_span};
use crate::language::Language;
use crate::{ExecutionFailure, SourceSpan, composite::scalars, source, types};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy)]
pub enum Query<'a> {
    Symbol(&'a str),
    Position(usize, usize),
    Failure(&'a str),
}

impl<'a> Query<'a> {
    pub fn symbol(name: &'a str) -> Result<Self, String> {
        if !name.split('.').all(source::identifier) {
            return Err("expected a visible symbol or dotted import path".into());
        }
        Ok(Self::Symbol(name))
    }

    pub fn position(at: &str) -> Result<Self, String> {
        let (line, column) = at.split_once(':').ok_or("expected LINE:COLUMN")?;
        let line = line.parse().ok().filter(|&n| n > 0).ok_or("invalid line")?;
        let column = column
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .ok_or("invalid byte column")?;
        Ok(Self::Position(line, column))
    }

    fn key(self) -> String {
        match self {
            Self::Symbol(name) => format!("s:{name}"),
            Self::Position(line, column) => format!("e:{line}:{}", column + 1),
            Self::Failure(_) => unreachable!("failure handles are decoded first"),
        }
    }
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Cause,
    Warning,
    Expression,
    ExpressionType,
    Definition,
    Type,
    Contract,
    Obligation,
    Effects,
    Reference,
    Caller,
    Test,
}

#[derive(Serialize)]
struct Item {
    kind: Kind,
    anchor: SourceSpan,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

#[derive(Default)]
struct Context {
    items: Vec<Item>,
    limitations: Vec<&'static str>,
    withheld_warnings: usize,
}

impl Context {
    fn add(&mut self, kind: Kind, anchor: SourceSpan, detail: impl Into<String>) {
        self.items.push(Item {
            kind,
            anchor,
            detail: detail.into(),
            id: None,
        });
    }
}

#[derive(Clone, Serialize)]
struct Page<'a> {
    version: u8,
    snapshot: String,
    // One byte is an upper-bound estimate for a usual byte-based tokenizer.
    budget: usize,
    cost: usize,
    items: &'a [Item],
    remaining: BTreeMap<Kind, usize>,
    next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimum_budget: Option<usize>,
    limitations: &'a [&'static str],
    withheld_warnings: usize,
}

/// Serialize the whole response (including the CLI's trailing newline) under
/// a conservative UTF-8 byte budget. No file, provider or test is executed.
pub fn retrieve(
    path: &Path,
    query: Query<'_>,
    budget: usize,
    cursor: Option<&str>,
) -> Result<String, String> {
    let (query, failure) = if let Query::Failure(id) = query {
        let (revision, index, selector) = handle(id).ok_or("invalid context failure ID")?;
        let query = if let Some(name) = selector.strip_prefix("s:") {
            Query::symbol(name)?
        } else if let Some(at) = selector.strip_prefix("e:") {
            Query::position(at)?
        } else {
            return Err("invalid context failure selector".into());
        };
        (query, Some((revision, index)))
    } else {
        (query, None)
    };
    let workspace = Workspace::discover_for_tests(path)
        .map_err(|_| "cannot discover context source or package")?;
    let entry = workspace.entry.clone();
    let (snapshot, mut context) =
        match Project::tests_in_workspace(workspace.clone(), BTreeMap::new(), true) {
            Ok(suite) if suite.project.files.contains_key(&entry) => {
                let context = collect(&suite.project, &suite.cases, query)?;
                (suite.project.source_snapshot(), context)
            }
            _ => {
                let text =
                    std::fs::read_to_string(&entry).map_err(|_| "cannot read context source")?;
                let overlays = BTreeMap::from([(entry.clone(), text.clone())]);
                match Project::resolve_entry(workspace, overlays, true) {
                    Ok(project) => {
                        let mut context = collect(&project, &[], query)?;
                        context
                            .limitations
                            .push("package_callers_and_tests_unavailable");
                        (project.source_snapshot(), context)
                    }
                    Err(reason) => rejected_entry(&entry, &text, &reason),
                }
            }
        };
    let selector = query.key();
    let mut revision = blake3::Hasher::new_derive_key("tessera context page v1");
    revision.update(snapshot.as_bytes());
    revision.update(entry.as_os_str().as_encoded_bytes());
    revision.update(selector.as_bytes());
    revision.update(
        &serde_json::to_vec(&(
            &context.items,
            &context.limitations,
            context.withheld_warnings,
        ))
        .map_err(|e| e.to_string())?,
    );
    let revision = revision.finalize().to_hex().to_string();
    let mut failure_count = 0;
    for item in &mut context.items {
        if item.kind == Kind::Cause {
            item.id = Some(format!("{revision}.{failure_count}.{selector}"));
            failure_count += 1;
        }
    }
    context.items.sort_by_key(|item| item.kind);
    if let Some((expected, index)) = failure {
        if expected != revision || index >= failure_count {
            return Err("stale or unknown context failure ID".into());
        }
        context.items[..=index].rotate_right(1);
    }
    let paging_revision = failure.map_or_else(
        || revision.clone(),
        |(_, index)| format!("{revision}-{index}"),
    );
    let offset = match cursor {
        None => 0,
        Some(cursor) => {
            let (snapshot, offset) = cursor.split_once('.').ok_or("invalid context cursor")?;
            if snapshot != paging_revision {
                return Err("stale context cursor or different query".into());
            }
            offset.parse().map_err(|_| "invalid context cursor")?
        }
    };
    page(&context, snapshot, budget, &paging_revision, offset)
}

fn handle(value: &str) -> Option<(&str, usize, &str)> {
    let mut parts = value.splitn(3, '.');
    let revision = parts.next()?;
    blake3::Hash::from_hex(revision).ok()?;
    Some((revision, parts.next()?.parse().ok()?, parts.next()?))
}

fn page(
    context: &Context,
    snapshot: blake3::Hash,
    budget: usize,
    revision: &str,
    offset: usize,
) -> Result<String, String> {
    let count = context.items.len();
    if offset > count {
        return Err("invalid context cursor offset".into());
    }
    let mut remaining = BTreeMap::new();
    for item in &context.items[offset..] {
        *remaining.entry(item.kind).or_default() += 1;
    }
    let mut page = Page {
        version: 1,
        snapshot: snapshot.to_hex().to_string(),
        budget,
        cost: 0,
        items: &[],
        remaining,
        next: (offset < count).then(|| format!("{revision}.{offset}")),
        minimum_budget: None,
        limitations: &context.limitations,
        withheld_warnings: context.withheld_warnings,
    };
    let mut item_bytes = 0;
    for end in offset + 1..=count {
        let item = &context.items[end - 1];
        item_bytes += serde_json::to_vec(item).map_err(|e| e.to_string())?.len();
        let mut candidate = page.clone();
        candidate.items = &[];
        let remaining = candidate.remaining.get_mut(&item.kind).unwrap();
        *remaining -= 1;
        if *remaining == 0 {
            candidate.remaining.remove(&item.kind);
        }
        candidate.next = (end < count).then(|| format!("{revision}.{end}"));
        let contents = item_bytes + (end - offset - 1); // Commas between items.
        if measure(&mut candidate, contents)? > budget {
            if end == offset + 1 {
                // The retry's budget field can gain digits too.
                while candidate.budget < candidate.cost {
                    candidate.budget = candidate.cost;
                    measure(&mut candidate, contents)?;
                }
                page.minimum_budget = Some(candidate.budget);
            }
            break;
        }
        candidate.items = &context.items[offset..end];
        page = candidate;
    }
    if measure(&mut page, 0)? > budget {
        return Err(format!(
            "context budget needs at least {} UTF-8 bytes for this page",
            page.cost
        ));
    }
    serde_json::to_string(&page).map_err(|e| e.to_string())
}

fn measure(page: &mut Page<'_>, contents: usize) -> Result<usize, String> {
    loop {
        let bytes = serde_json::to_vec(page).map_err(|e| e.to_string())?;
        let cost = bytes.len() + contents + 1; // CLI newline.
        if cost == page.cost {
            return Ok(cost);
        }
        page.cost = cost;
    }
}

fn collect(
    project: &Project,
    tests: &[super::TestCase],
    query: Query<'_>,
) -> Result<Context, String> {
    let entry = &project.workspace.entry;
    let file = &project.files[entry];
    let (target, expression) = match query {
        Query::Symbol(name) => (project.context_target(name)?, None),
        Query::Position(line, column) => {
            let source = &project.loaded_sources.as_ref().unwrap()[entry];
            let (definition, expression) = expression_at(
                source,
                Language::of(file.module.edition),
                &file.module.definitions,
                line,
                column,
            )
            .ok_or("no expression at that source position")?;
            let target = file.bindings[&definition.name.text].target.clone();
            (target, Some(expression))
        }
        Query::Failure(_) => unreachable!(),
    };
    let def = project
        .definition(&target)
        .ok_or("context requires a definition or type")?;
    let declaration = source_span(&target.module, &def.name);
    let local = target.module == *entry;
    let reachable = project.reachable(&target);
    let secret = project.context_secret(&reachable);
    let mut context = Context::default();

    for (path, resolved) in &project.files {
        let visible = path == entry && !secret;
        for warning in &resolved.warnings {
            if visible {
                context.add(
                    Kind::Warning,
                    source_span(path, &warning.site),
                    &warning.message,
                );
            } else {
                context.withheld_warnings += 1;
            }
        }
        for (span, _) in &resolved.confusables {
            if visible {
                context.add(
                    Kind::Warning,
                    SourceSpan {
                        file: Some(path.clone()),
                        line: span.line + 1,
                        start: span.start,
                        end: span.end,
                    },
                    "confusable identifier",
                );
            } else {
                context.withheld_warnings += 1;
            }
        }
    }

    if secret {
        context
            .limitations
            .push("secret_or_unclassified_context_withheld");
    } else if let Some((expression, kind)) = expression {
        context.add(
            Kind::Expression,
            SourceSpan {
                file: Some(entry.clone()),
                ..expression
            },
            kind,
        );
    }
    let name = match query {
        Query::Symbol(name) => name,
        _ => &def.name.text,
    };
    context.add(Kind::Definition, declaration.clone(), name);
    if secret {
        return Ok(context);
    }

    for part in &def.signature {
        context.add(
            Kind::Type,
            source_span(&target.module, part),
            redact(&part.text),
        );
    }
    if !local {
        context.limitations.push("imported_body_not_inspected");
    }
    for clause in &def.clauses {
        let detail = if local {
            redact(&clause.text)
        } else {
            clause
                .text
                .split_whitespace()
                .next()
                .unwrap_or("contract")
                .into()
        };
        context.add(Kind::Contract, source_span(&target.module, clause), detail);
    }
    if let Some(effects) = project.effects(&target) {
        context.add(Kind::Effects, declaration.clone(), effects.to_string());
        for failure in &effects.checked_failures {
            context.add(
                Kind::Obligation,
                declaration.clone(),
                format!("possible checked failure: {failure}"),
            );
        }
    }
    if def.is_type_declaration() {
        if let Some(alias) = &def.type_alias
            && def.variant.is_none()
        {
            context.add(
                Kind::Type,
                source_span(&target.module, alias),
                redact(&alias.text),
            );
        }
    } else if def.is_hole() && !project.has_host_provider(&target) {
        context.add(Kind::Cause, declaration.clone(), "missing implementation");
    } else if local && !compiler_facts(project, &target, def, &declaration, query, &mut context) {
        context.withheld_warnings += context
            .items
            .iter()
            .filter(|i| i.kind == Kind::Warning)
            .count();
        context.items.retain(|item| item.kind == Kind::Definition);
        context
            .limitations
            .push("secret_or_unclassified_context_withheld");
        return Ok(context);
    }

    for (path, resolved) in &project.files {
        if resolved.package_root != project.workspace.root {
            continue;
        }
        for caller in &resolved.module.definitions {
            if path != entry && !caller.public {
                continue;
            }
            let references = &resolved.references[&caller.name.text];
            let sites = references.iter().filter(|r| r.target == target);
            let mut sites = sites.peekable();
            if sites.peek().is_none() {
                continue;
            }
            let caller_target = Target {
                module: path.clone(),
                definition: Some(caller.name.text.clone()),
            };
            if project.context_secret(&project.reachable(&caller_target)) {
                continue;
            }
            for r in sites {
                context.add(Kind::Caller, source_span(path, &r.site), &caller.name.text);
            }
        }
    }
    if local {
        for r in &file.references[&def.name.text] {
            context.add(Kind::Reference, source_span(entry, &r.site), &r.site.text);
        }
    }
    for test in tests {
        if test.target.as_ref() == Some(&target)
            || test.references.iter().any(|r| r.target == target)
        {
            // Test titles, fixtures, and even other helpers in the test may be private.
            context.add(
                Kind::Test,
                source_span(&test.file, &test.site),
                "direct test reference",
            );
        }
    }
    Ok(context)
}

impl Project {
    fn context_target(&self, symbol: &str) -> Result<Target, String> {
        let mut file = &self.files[&self.workspace.entry];
        let mut parts = symbol.split('.').enumerate().peekable();
        while let Some((index, part)) = parts.next() {
            let binding = file
                .bindings
                .get(part)
                .filter(|b| index == 0 || b.public)
                .ok_or("no visible context symbol")?;
            if parts.peek().is_none() {
                return Ok(binding.target.clone());
            }
            if binding.target.definition.is_some() {
                break;
            }
            file = &self.files[&binding.target.module];
        }
        Err("no visible context symbol".into())
    }

    fn context_secret(&self, reachable: &std::collections::BTreeSet<Target>) -> bool {
        let classified = || -> Result<bool, String> {
            if self.uses_secret_types(reachable)? {
                return Ok(true);
            }
            let names = self.nominal_names();
            let types = self.classified_nominals(&names)?;
            for target in reachable {
                let def = self.definition(target).ok_or("missing definition")?;
                if let Some((owner, _)) = self.constructor(&self.files[&target.module], target)
                    && names
                        .get(&Target {
                            module: target.module.clone(),
                            definition: Some(owner.name.text.clone()),
                        })
                        .is_some_and(|name| types[name].secret)
                {
                    return Ok(true);
                }
                for part in def.signature.iter().chain(def.type_parts()) {
                    let expanded = self.expand_part(&target.module, part, 0, &names)?;
                    if scalars::type_names(&expanded).any(|name| {
                        scalars::is_secret_type_name(name)
                            || types.get(name).is_some_and(|t| t.secret)
                    }) {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        };
        classified().unwrap_or(true)
    }
}

fn expression_at<'a>(
    text: &str,
    language: Language,
    definitions: &'a [Definition],
    line: usize,
    column: usize,
) -> Option<(&'a Definition, (SourceSpan, String))> {
    let mut lines = text.split_inclusive('\n');
    let line_start: usize = lines.by_ref().take(line - 1).map(str::len).sum();
    let row = lines.next()?.trim_end_matches(['\r', '\n']);
    if column >= row.len() || !row.is_char_boundary(column) {
        return None;
    }
    let def = definitions.iter().find(|d| {
        d.body
            .iter()
            .any(|part| part.line + 1 == line && (part.start..part.end).contains(&column))
    })?;
    let erased = super::without_local_types(text);
    let tree = crate::syntax_tree::parse(&erased, language);
    let byte = line_start + column;
    use crate::syntax_tree::NodeKind;
    let node = tree
        .nodes
        .iter()
        .filter(|n| {
            n.span.contains(&byte)
                && !matches!(
                    n.kind,
                    NodeKind::Token
                        | NodeKind::File
                        | NodeKind::Definition
                        | NodeKind::Suite
                        | NodeKind::Error
                )
        })
        .min_by_key(|n| n.span.len())?;
    Some((
        def,
        (
            SourceSpan {
                file: None,
                line,
                start: node.span.start.saturating_sub(line_start),
                end: (node.span.end - line_start).min(row.len()),
            },
            format!("{:?}", node.kind),
        ),
    ))
}

/// Return false if the scalar checker finds additional classified slots.
fn compiler_facts(
    project: &Project,
    target: &Target,
    def: &Definition,
    site: &SourceSpan,
    query: Query<'_>,
    out: &mut Context,
) -> bool {
    let linked = match project.link_definition_with_failure(&target.module, def) {
        Ok(linked) => linked,
        Err(failure) => {
            add_failure(out, site, failure);
            return true;
        }
    };
    if linked.has_host_calls() {
        out.limitations.push("provider_body_not_checked");
        return true;
    }
    if let Ok((signature, _)) = types::interface_type(&linked.source) {
        out.add(Kind::Type, site.clone(), redact(&signature));
        if let Ok(checks) = linked.failure_sites() {
            for (line, check) in checks {
                if let Some(anchor) = linked.observation_fragment(line)
                    && anchor.file == site.file
                {
                    // The source anchor identifies the operation without a
                    // slot spelling that may contain a generated helper name.
                    let detail = check
                        .split_once(": ")
                        .map_or(check.as_str(), |(_, reason)| reason);
                    out.add(Kind::Obligation, anchor.clone(), redact(detail));
                }
            }
        }
        return true;
    }
    match linked.composite_program_with_failure() {
        Ok(program) => {
            if let Some((signature, requirements)) = program.array_interface() {
                out.add(Kind::Type, site.clone(), redact(&signature));
                for requirement in requirements {
                    out.add(Kind::Obligation, site.clone(), redact(&requirement));
                }
            }
            if let Some(plan) = program.scalar_plan() {
                if plan.has_secret_data() {
                    return false;
                }
                out.add(Kind::Type, site.clone(), redact(&plan.inferred_signature()));
            }
            if let Query::Position(line, column) = query
                && let Some((labels, graph)) = program.typed_labels()
            {
                for (node, label) in graph.nodes.iter().zip(labels.iter().skip(1)) {
                    if let Some(anchor) = node
                        .operation_span
                        .as_ref()
                        .and_then(|generated| linked.observation_span(generated))
                        .filter(|anchor| {
                            anchor.file == site.file
                                && anchor.line == line
                                && (anchor.start..anchor.end).contains(&column)
                        })
                    {
                        out.add(Kind::ExpressionType, anchor, redact(label));
                    }
                }
            }
            for lint in program.scalar_lints() {
                let anchor = stated_line(lint)
                    .and_then(|line| linked.observation_fragment(line))
                    .filter(|s| s.file == site.file);
                if let Some(anchor) = anchor {
                    out.add(
                        Kind::Warning,
                        anchor.clone(),
                        "unused Result; handle it or call discard",
                    );
                } else {
                    out.withheld_warnings += 1;
                }
            }
        }
        Err(mut failure) => {
            if failure.call.is_none() && failure.declaration.is_none() {
                failure.call = stated_line(&failure.message)
                    .and_then(|line| linked.observation_fragment(line).cloned())
                    .map(Box::new);
            }
            add_failure(out, site, linked.remap_execution_failure(failure));
        }
    }
    true
}

fn stated_line(message: &str) -> Option<usize> {
    message
        .strip_prefix("line ")?
        .split([',', ':'])
        .next()?
        .parse()
        .ok()
}

fn add_failure(out: &mut Context, site: &SourceSpan, failure: ExecutionFailure) {
    let anchor = failure.call.as_deref().or(failure.declaration.as_deref());
    let visible = anchor.filter(|anchor| anchor.file == site.file);
    let detail = match failure.operation.as_deref() {
        Some("array_call_shape") => "array call has incompatible dimensions",
        Some("array_call_type") => "array call has incompatible argument types",
        _ => diagnostic_class(&failure.message),
    };
    out.add(Kind::Cause, visible.unwrap_or(site).clone(), detail);
    if anchor.is_some() && visible.is_none() {
        out.limitations
            .push("dependency_diagnostic_location_withheld");
    }
}

// Raw diagnostics can embed private names, source fragments and literal data.
fn diagnostic_class(message: &str) -> &'static str {
    if message.contains("has no implementation") {
        "missing implementation"
    } else if message.contains("private") || message.contains("no export") {
        "unavailable import or private declaration"
    } else if message.contains("unknown name") {
        "unresolved name"
    } else if message.contains("dimension") || message.contains("shape") {
        "incompatible or unsupported shape"
    } else if message.contains("field") {
        "invalid field selection or record type"
    } else if message.contains("argument") {
        "invalid call arguments"
    } else {
        "static check rejected or unsupported"
    }
}

fn rejected_entry(entry: &Path, text: &str, reason: &str) -> (blake3::Hash, Context) {
    let mut parts = reason
        .strip_prefix(&format!("{}:", entry.display()))
        .unwrap_or("")
        .splitn(3, ':');
    let line = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let start = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .unwrap_or(0);
    let mut context = Context::default();
    context
        .limitations
        .push("resolution_failed_entry_snapshot_only");
    context.add(
        Kind::Cause,
        SourceSpan {
            file: Some(entry.to_owned()),
            line,
            start,
            end: start,
        },
        diagnostic_class(reason),
    );
    (blake3::hash(text.as_bytes()), context)
}

fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut cursor = 0;
    let scan = source::scan(text);
    if !scan.problems.is_empty() {
        return "detail unavailable".into();
    }
    for token in scan.tokens {
        if matches!(
            token.kind,
            source::Kind::Text | source::Kind::Rune | source::Kind::Comment | source::Kind::Doc
        ) {
            out.push_str(&text[cursor..token.span.start]);
            out.push_str("<literal omitted>");
            cursor = token.span.end;
        }
    }
    out.push_str(&text[cursor..]);
    out
}
