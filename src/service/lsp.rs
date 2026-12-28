use super::{Error, Result, edits, engine::Engine, number, text};
use serde_json::{Value, json};
use std::{collections::HashMap, process::ExitCode};
use tessera::Safety;
use tessera::language::Language;
mod modules;
mod preview;
mod semantic;
mod view_edit;

struct Document {
    version: i64,
    source: String,
    language: Language,
    // Keep the last valid revision as an edit base, never as the answer
    // to a query about a broken buffer.
    last: Option<u64>,
    valid: bool,
    synced: bool,
    // Hover text for documents the revision engine does not hold: composite
    // and array programs, and specifications.
    summary: Option<String>,
    // Inferred types of named values: (name, one-based line, type).
    bindings: Vec<(String, usize, String)>,
    module: Option<modules::State>,
    // Checks inference could not discharge: (zero-based line, what).
    failures: Vec<(usize, String)>,
    // Undeclared preconditions of public definitions, by definition name.
    hidden: Vec<(tessera::names::Span, tessera::lint::HiddenPrecondition)>,
}

/// Failure sites with zero-based lines.
fn failures(code: &str) -> Vec<(usize, String)> {
    tessera::types::failure_sites_at_calls(code, &|name| name.to_owned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(line, what)| Some((line.checked_sub(1)?, what)))
        .collect()
}

/// Which frontend reads a document. Mirrors the CLI's dispatch.
enum Frontend {
    Graph,
    Composite,
    // The package syntax in notes/language: `pub`, `use`, `type`, tests and
    // hanging headers. Checked lexically until its frontend lands.
    Module,
}

fn module_syntax(code: &str) -> bool {
    code.lines().any(|l| {
        let first = l.split_whitespace().next();
        (!l.starts_with(char::is_whitespace)
            && (matches!(first, Some("pub" | "use" | "type" | "test" | "property"))
                || l.starts_with("bench \"")))
            || (l.starts_with(char::is_whitespace)
                && (matches!(first, Some("spec" | "effects" | "←"))
                    || first.is_some_and(|w| w.starts_with(':'))))
    })
}

fn frontend(code: &str, language: Language) -> Frontend {
    if module_syntax(code) || tessera::modules::has_interface(code, language) {
        Frontend::Module
    } else if !tessera::report_header(code) && tessera::composite::Program::uses_extensions(code) {
        Frontend::Composite
    } else {
        Frontend::Graph
    }
}

/// The inferred signature and remaining checks, without per-node detail.
fn types(code: &str) -> Option<String> {
    let text = tessera::types::describe(code).ok()?;
    let mut lines = text.lines();
    let mut out = format!("Type: {}", lines.next()?);
    for check in lines.filter(|l| l.trim_start().starts_with("check ")) {
        out.push('\n');
        out.push_str(check);
    }
    Some(out)
}

fn verdict(v: &tessera::Specification) -> (String, Option<u8>) {
    use tessera::Specification::*;
    match v {
        Report => (
            "Report: each admitted input determines ordered values or arithmetic failure.".into(),
            None,
        ),
        Complete(reason) => (
            format!("Complete: exactly one output per admitted input.\n{reason}"),
            None,
        ),
        Ambiguous {
            input,
            first,
            second,
        } => (
            format!(
                "Ambiguous: both outputs satisfy every promise.\ninput {input:?}\noutput A {first:?}\noutput B {second:?}"
            ),
            Some(2),
        ),
        NoOutput { input, reason } => (
            format!("No valid output for input {input:?}.\n{reason}"),
            Some(1),
        ),
        Inconclusive { tested } => (
            format!(
                "Inconclusive: {tested} admitted test cases. Bounded search cannot establish completeness."
            ),
            Some(3),
        ),
    }
}

pub struct Server {
    observation_policy: tessera::observe::CapturePolicy,
    engine: Engine,
    docs: HashMap<String, Document>,
    require_init: bool,
    initialized: bool,
    shutdown: bool,
    pub exit: Option<ExitCode>,
    // The client resolves code action edits lazily.
    resolve_edits: bool,
    view_edit: view_edit::Review,
    preview: preview::State,
}

fn reported_line(message: &str) -> Option<usize> {
    message
        .strip_prefix("line ")
        .and_then(|s| s.split_once(':'))
        .and_then(|(n, _)| n.parse::<usize>().ok())
        .and_then(|line| line.checked_sub(1))
}

fn issue(source: &str, message: String, severity: u8) -> Value {
    let line = reported_line(&message)
        .unwrap_or(0)
        .min(source.lines().count().saturating_sub(1));
    let end = source
        .lines()
        .nth(line)
        .unwrap_or("")
        .encode_utf16()
        .count();
    json!({"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":end}},
        "severity":severity,"source":"tessera","message":message})
}

fn word_at(source: &str, at: usize) -> Option<&str> {
    use tessera::source::Kind;
    let scan = tessera::source::scan(source);
    let tokens = &scan.tokens;
    for token in tokens {
        if token.span.contains(&at) && token.kind == Kind::Symbol {
            let symbol = &source[token.span.clone()];
            if tessera::catalogue::find(symbol).next().is_some() {
                return Some(symbol);
            }
        }
    }
    tokens
        .iter()
        .find(|t| t.kind == Kind::Name && t.span.start <= at && at <= t.span.end)
        .map(|t| &source[t.span.clone()])
}

// LSP positions count UTF-16 units within a line; names use byte columns.
fn byte_column(source: &str, pos: &Value) -> Result<(usize, usize)> {
    let line = number(pos, "line")? as usize;
    let at = edits::offset(source, pos)?;
    let start = source[..at].rfind('\n').map_or(0, |n| n + 1);
    Ok((line, at - start))
}

fn range(source: &str, span: tessera::names::Span) -> Value {
    let text = source.lines().nth(span.line).unwrap_or("");
    let units = |b: usize| text[..b.min(text.len())].encode_utf16().count();
    json!({"start":{"line":span.line,"character":units(span.start)},
        "end":{"line":span.line,"character":units(span.end)}})
}

fn source_diagnostic(source: &str, p: &tessera::source::Problem) -> Value {
    let span = tessera::names::Span {
        line: p.line,
        start: p.column,
        end: p.column + p.end - p.at,
    };
    json!({"range":range(source, span),"severity":1,"source":"tessera","message":p.message})
}

fn parse_diagnostics(source: &str, language: Language, message: String, issues: &mut Vec<Value>) {
    let erased = tessera::modules::without_local_types(source);
    let tree = tessera::syntax_tree::parse(&erased, language);
    // Legacy frontends can accept syntax the shared tree does not model, such
    // as a separate signature. Preserve a backend error on a different line.
    let line = reported_line(&message);
    if !tree
        .problems
        .iter()
        .any(|p| line.is_none_or(|l| p.line == l))
    {
        issues.push(issue(source, message, 1));
    } else {
        issues.extend(tree.problems.iter().map(|p| source_diagnostic(source, p)));
    }
}

/// The warning for a public definition's undeclared precondition.
fn hidden_diagnostic(
    source: &str,
    name: tessera::names::Span,
    hidden: &tessera::lint::HiddenPrecondition,
) -> Value {
    let what = &source.lines().nth(name.line).unwrap_or("")[name.start..name.end];
    // Information when the clause cannot be declared yet: nothing to fix.
    json!({"range":range(source, name),"severity":if hidden.declarable { 2 } else { 3 },
        "source":"tessera","message":tessera::lint::message(what, hidden)})
}

/// Quick fixes that declare undeclared preconditions on the requested lines.
fn precondition_actions(doc: &Document, uri: &str, requested: &Value) -> Vec<Value> {
    let lines = requested["start"]["line"].as_u64().unwrap_or(0) as usize
        ..=requested["end"]["line"].as_u64().unwrap_or(u64::MAX) as usize;
    let position = |(line, column): (usize, usize)| {
        let text = doc.source.lines().nth(line).unwrap_or("");
        json!({"line":line,"character":text[..column.min(text.len())].encode_utf16().count()})
    };
    doc.hidden
        .iter()
        .filter(|(name, hidden)| {
            hidden.declarable && (requested.is_null() || lines.contains(&name.line))
        })
        .map(|(name, hidden)| {
            json!({
                "title":format!("Declare `{}`", hidden.requirement),
                "kind":"quickfix","isPreferred":true,
                "diagnostics":[hidden_diagnostic(&doc.source, *name, hidden)],
                "edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},
                    "edits":[{"range":{"start":position(hidden.start),"end":position(hidden.end)},
                        "newText":hidden.text}]}]}
            })
        })
        .collect()
}

fn normalization_actions(doc: &Document, uri: &str, requested: &Value) -> Result<Vec<Value>> {
    let selection = if requested.is_null() {
        None
    } else {
        Some((
            edits::offset(&doc.source, &requested["start"])?,
            edits::offset(&doc.source, &requested["end"])?,
        ))
    };
    let mut actions = vec![];
    for problem in tessera::source::scan(&doc.source).problems {
        if let Some(replacement) = &problem.replacement
            && selection.is_none_or(|(start, end)| {
                start < problem.end && (problem.at < end || start == end && problem.at == start)
            })
        {
            let diagnostic = source_diagnostic(&doc.source, &problem);
            actions.push(json!({
                "title":format!("Replace identifier with '{replacement}'"),
                "kind":"quickfix","diagnostics":[diagnostic],
                "edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},
                    "edits":[{"range":diagnostic["range"],"newText":replacement}]}]}
            }));
        }
    }
    Ok(actions)
}

/// Whether the definition whose header starts on this line has a signature,
/// after its parameters or on the next line.
fn signed(lines: &[&str], line: usize) -> bool {
    let header = lines[line].split('←').next().unwrap();
    header.contains([':', '→'])
        || lines
            .get(line + 1)
            .is_some_and(|next| next.trim_start().starts_with([':', '→']))
}

// The inferred type of a declared name, when the parser recorded it.
fn binding_type(doc: &Document, symbol: &tessera::names::Symbol) -> Option<String> {
    let line = symbol.declaration.line + 1;
    doc.bindings
        .iter()
        .find(|(n, l, _)| *n == symbol.name && *l == line)
        .map(|(_, _, t)| t.clone())
}

impl Server {
    /// Hover inside a `sim` scenario: harness words from the scenario
    /// vocabulary, run bindings by what they hold, and `main(...)` as `main`.
    fn scenario_hover(
        &self,
        uri: &str,
        line: usize,
        col: usize,
        symbol: Option<&tessera::names::Symbol>,
    ) -> Option<Value> {
        use tessera::simulation::native::vocabulary::{self, Role};
        let doc = self.docs.get(uri)?;
        let scenarios = tessera::names::scenario_lines(&doc.source, doc.language);
        if !scenarios.iter().any(|lines| lines.contains(&line)) {
            return None;
        }
        let text = |value: String| Some(json!({"contents":{"kind":"plaintext","value":value}}));
        if let Some((role, name)) = vocabulary::word_at(&doc.source, doc.language, line, col) {
            return text(vocabulary::entry(role, name)?.describe());
        }
        let symbol = symbol?;
        let declared = symbol.declaration;
        match symbol.kind {
            tessera::names::Kind::Definition => {
                self.import_at(uri, declared.line, declared.start, true)
            }
            tessera::names::Kind::Binding => {
                let name = &symbol.name;
                let value = vocabulary::binding_value(&doc.source, declared.line)?;
                if value != "main" {
                    // `binding ← sim.writeHandle(…)`, with this binding's name.
                    let entry = vocabulary::entry(Role::Run, value)?;
                    let call = entry.usage.rsplit('←').next().unwrap_or(entry.usage);
                    return text(format!(
                        "{name} ← {} — run action\n\n{}",
                        call.trim(),
                        entry.doc
                    ));
                }
                let result =
                    tessera::modules::parse_edition(uri, &doc.source, tessera::modules::EDITION)
                        .ok()
                        .and_then(|module| {
                            let main = module.definitions.iter().find(|d| d.name.text == "main")?;
                            let signature = main
                                .signature
                                .iter()
                                .map(|part| part.text.as_str())
                                .collect::<Vec<_>>()
                                .join(" ");
                            Some(signature.rsplit_once('→')?.1.trim().to_owned())
                        })
                        .map_or(String::new(), |ty| format!(" : {ty}"));
                text(format!(
                    "{name}{result}\n\nThe outcome of this run's `main(...)` call, or `Crashed` if an injected crash stopped it. Compare it in `expect` with `{name} is Ok | Err | Crashed`, `{name} = Err(ERROR)` or `sim.output({name}) = \"…\"`, and retain it with `sim.acknowledge(\"{name}\")`."
                ))
            }
            _ => None,
        }
    }
}

/// A lens on each native test declaration and table row in a module file.
fn test_lenses(uri: &str, source: &str, version: i64) -> Vec<Value> {
    use tessera::modules::{TestDeclarationId, TestRowId};
    let path = modules::path(uri).unwrap_or_else(|| uri.into());
    let edition = modules::path(uri)
        .and_then(|p| tessera::modules::source_edition(&p, None).ok())
        .unwrap_or(tessera::modules::EDITION);
    let Ok(module) = tessera::modules::parse_edition(&path, source, edition) else {
        return vec![];
    };
    let lens = |line: usize, title: String, mut case: Value| {
        case["version"] = json!(version);
        let at = json!({"line":line,"character":0});
        json!({"range":{"start":at,"end":at},
            "command":{"title":title,"command":"tessera.showTest","arguments":[case]}})
    };
    let mut out = vec![];
    for test in &module.tests {
        let id = serde_json::to_value(&test.id).unwrap_or_default();
        let title = match &test.id {
            TestDeclarationId::Bench(_) => continue,
            TestDeclarationId::Test(name) => format!("test \"{name}\""),
            TestDeclarationId::Table(name) => {
                let rows = test.rows.len();
                format!(
                    "{rows} example{} of {name}",
                    if rows == 1 { "" } else { "s" }
                )
            }
            TestDeclarationId::Property(name) => {
                let names: Vec<&str> = test
                    .generators
                    .iter()
                    .map(|g| g.name.text.as_str())
                    .collect();
                format!("property \"{name}\" for all {}", names.join(", "))
            }
        };
        out.push(lens(
            test.header.line,
            title,
            json!({"uri":uri,"declaration":id}),
        ));
        for row in &test.rows {
            let label = match &row.id {
                TestRowId::Label(l) => l.clone(),
                TestRowId::Ordinal(n) => format!("row {n}"),
            };
            let case = json!({"uri":uri,"declaration":id,"row":serde_json::to_value(&row.id).unwrap_or_default()});
            out.push(lens(row.arguments.line, label, case));
        }
    }
    out
}

/// An LSP position for a byte offset.
fn position(source: &str, at: usize) -> Value {
    let line = source[..at].matches('\n').count();
    let start = source[..at].rfind('\n').map_or(0, |n| n + 1);
    json!({"line":line,"character":source[start..at].encode_utf16().count()})
}

/// One edit turning `old` into `new`: the differing middle, between their
/// longest common prefix and suffix.
fn replacement(old: &str, new: &str) -> Value {
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let mut suffix = old[prefix..]
        .bytes()
        .rev()
        .zip(new[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    json!({"range":{"start":position(old, prefix),"end":position(old, old.len() - suffix)},
        "newText":&new[prefix..new.len() - suffix]})
}

fn diagnostics(uri: &str, version: i64, issues: Vec<Value>) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
        "params":{"uri":uri,"version":version,"diagnostics":issues}})
}

impl Server {
    pub fn new(require_init: bool, observation_policy: tessera::observe::CapturePolicy) -> Self {
        Self {
            observation_policy,
            engine: Engine::default(),
            docs: HashMap::new(),
            require_init,
            initialized: false,
            shutdown: false,
            exit: None,
            resolve_edits: false,
            view_edit: view_edit::Review::default(),
            preview: preview::State::default(),
        }
    }

    fn update(&mut self, uri: &str, source: String, version: i64) -> Value {
        let previous = self.docs.get(uri).and_then(|d| d.last);
        let mut issues = vec![];
        let mut doc = Document {
            source,
            language: Language::Today,
            version,
            last: previous,
            valid: false,
            synced: true,
            summary: None,
            bindings: vec![],
            module: None,
            failures: vec![],
            hidden: vec![],
        };
        let edition = match modules::path(uri)
            .map(|path| tessera::modules::source_edition(&path, None))
            .transpose()
        {
            Ok(edition) => edition.unwrap_or(tessera::modules::EDITION),
            Err(message) => {
                issues.push(issue(&doc.source, message, 1));
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
        };
        doc.language = Language::of(edition);
        // Lexical problems point at the exact opener or character.
        let scanned = tessera::source::scan(&doc.source);
        for p in &scanned.problems {
            issues.push(source_diagnostic(&doc.source, p));
        }
        if !scanned.problems.is_empty() {
            self.docs.insert(uri.into(), doc);
            return diagnostics(uri, version, issues);
        }
        for warning in tessera::modules::prelude_warnings(&doc.source, doc.language) {
            let site = warning.site;
            let span = tessera::names::Span {
                line: site.line,
                start: site.start,
                end: site.end,
            };
            issues.push(json!({"range":range(&doc.source, span),
                "severity":2,"source":"tessera","message":warning.message}));
        }
        for (span, message) in tessera::names::confusables(&doc.source, doc.language) {
            issues.push(json!({"range":range(&doc.source, span),"severity":2,
                "source":"tessera","message":message}));
        }
        let code = match tessera::source::strip(&doc.source) {
            Ok(code) => code,
            Err(e) => {
                parse_diagnostics(&doc.source, doc.language, e, &mut issues);
                if tessera::modules::has_interface(&doc.source, doc.language)
                    && modules::path(uri).is_some()
                {
                    doc.module = Some(modules::State::broken(issues.clone()));
                }
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
        };
        match frontend(&code, doc.language) {
            Frontend::Graph => {}
            Frontend::Module => {
                let module = tessera::modules::parse_edition(uri, &doc.source, edition);
                // A module header can parse while its body is still being
                // typed. The shared tree reports insertion points for missing
                // syntax without requiring the body to be executable.
                let mut problems = tessera::modules::local_type_problems(&doc.source);
                if problems.is_empty() {
                    let erased = tessera::modules::without_local_types(&doc.source);
                    problems = tessera::syntax_tree::parse(&erased, doc.language).problems;
                    problems.retain(|p| module.is_err() || p.at == p.end);
                }
                let syntax: Vec<_> = problems
                    .iter()
                    .map(|p| source_diagnostic(&doc.source, p))
                    .collect();
                if !syntax.is_empty() {
                    issues.extend(syntax);
                    if tessera::modules::has_interface(&code, doc.language)
                        && modules::path(uri).is_some()
                    {
                        // The other errors, such as unknown names.
                        doc.module = Some(modules::State::broken(issues.clone()));
                    }
                    self.docs.insert(uri.into(), doc);
                    return diagnostics(uri, version, issues);
                }
                if let Ok(module) = module {
                    let mut summaries = Vec::new();
                    for def in module
                        .definitions
                        .iter()
                        .filter(|d| d.spec.is_some() && d.is_hole())
                    {
                        let line = def.name.line + 1;
                        match def.header().and_then(|h| tessera::specification(&h)) {
                            Ok(v) => {
                                let (text, severity) = verdict(&v);
                                if let Some(level) = severity {
                                    issues.push(issue(
                                        &doc.source,
                                        format!("line {line}: {text}"),
                                        level,
                                    ));
                                }
                                summaries.push(format!(
                                    "{text}\n{}: implementation missing",
                                    def.name.text
                                ));
                            }
                            Err(e) => {
                                issues.push(issue(&doc.source, format!("line {line}: {e}"), 1))
                            }
                        }
                    }
                    if !summaries.is_empty() {
                        doc.summary = Some(summaries.join("\n"));
                    }
                }
                if tessera::modules::has_interface(&code, doc.language) {
                    if modules::path(uri).is_some() {
                        doc.module = Some(modules::State::new(issues.clone()));
                    } else if issues.is_empty() {
                        match modules::unsaved(&doc.source) {
                            Ok(bindings) => doc.bindings = bindings,
                            Err(errors) => {
                                for error in errors {
                                    parse_diagnostics(
                                        &doc.source,
                                        doc.language,
                                        error,
                                        &mut issues,
                                    );
                                }
                                let mut seen = vec![];
                                issues.retain(|issue| {
                                    let new = !seen.contains(issue);
                                    seen.push(issue.clone());
                                    new
                                });
                            }
                        }
                    }
                }
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
            Frontend::Composite => {
                match tessera::composite::Program::parse(&code) {
                    Ok(_) => {
                        doc.summary = Some(types(&code).unwrap_or_default());
                        doc.bindings = tessera::types::bindings(&code).unwrap_or_default();
                        doc.failures = failures(&code);
                    }
                    Err(e) => parse_diagnostics(&doc.source, doc.language, e, &mut issues),
                }
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
        }
        match self.engine.parse_graph(previous, doc.source.clone(), None) {
            Ok(id) => {
                let analysis = self
                    .engine
                    .get(id)
                    .unwrap()
                    .graph()
                    .unwrap()
                    .analyze_static();
                if analysis.safety == Safety::Impossible || analysis.unresolved > 0 {
                    issues.push(issue(
                        &doc.source,
                        analysis.to_string(),
                        if analysis.safety == Safety::Impossible {
                            1
                        } else {
                            2
                        },
                    ));
                }
                doc.last = Some(id);
                doc.valid = true;
                doc.summary = types(&code);
                doc.bindings = tessera::types::bindings(&code).unwrap_or_default();
                doc.failures = failures(&code);
                // Document snapshots are transient. Keep the accepted head
                // and explicit speculative branches, retire the old buffer.
                if let Some(old) = previous {
                    let _ = self.engine.forget(old);
                }
            }
            Err(err) => parse_diagnostics(&doc.source, doc.language, err.message, &mut issues),
        }
        self.docs.insert(uri.into(), doc);
        diagnostics(uri, version, issues)
    }

    /// Completion items at a zero-based line and byte column. Clients filter
    /// by the word being typed, so every candidate in scope is returned.
    fn completions(
        &self,
        uri: &str,
        (source, language): (&str, Language),
        line: usize,
        col: usize,
    ) -> Vec<Value> {
        use tessera::names::Kind;
        let text = source.lines().nth(line).unwrap_or("");
        let before = &text[..col.min(text.len())];
        let word = before.len()
            - before
                .chars()
                .rev()
                .take_while(|c| *c == '_' || (c.is_alphanumeric() && *c != '²'))
                .map(char::len_utf8)
                .sum::<usize>();
        let lead = &before[..word];
        let item = |label: &str, kind: u8, detail: &str| json!({"label":label,"kind":kind,"detail":detail});
        let exports = |target| {
            self.exports(uri, source, target)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, sig)| item(&name, 3, &sig))
                .collect::<Vec<_>>()
        };
        let words: Vec<&str> = lead.split_whitespace().collect();
        let importing = words.first() == Some(&"use")
            || words.first() == Some(&"pub") && words.get(1) == Some(&"use");
        // `use m (me|`: names the module exports.
        if importing {
            return if lead.contains('(') && !lead.contains(')') {
                exports(modules::Export::Import(line))
            } else {
                vec![]
            };
        }
        // `s.va|`: a namespace's exports; a record's fields are not listed.
        if let Some(head) = lead.strip_suffix('.') {
            let alias = head
                .rsplit(|c: char| !(c == '_' || c.is_alphanumeric()))
                .next()
                .unwrap_or("");
            return tessera::names::visible(source, language, line, col)
                .into_iter()
                .find(|s| s.name == alias && s.kind == Kind::Import)
                .map_or(vec![], |_| exports(modules::Export::Namespace(alias)));
        }
        let mut items: Vec<Value> = tessera::names::visible(source, language, line, col)
            .into_iter()
            .filter(|s| s.declaration.line != line || s.declaration.end < col)
            .map(|s| {
                let (kind, detail) = match s.kind {
                    Kind::Definition => (3, "definition"),
                    Kind::Parameter => (6, "parameter"),
                    Kind::Binding => (6, "binding"),
                    Kind::Index => (6, "index"),
                    Kind::Shape => (25, "shape variable"),
                    Kind::Type => (7, "type"),
                    Kind::Constructor => (20, "constructor"),
                    Kind::Import => (9, "import"),
                };
                item(&s.name, kind, detail)
            })
            .collect();
        let taken: std::collections::HashSet<String> = items
            .iter()
            .map(|i| i["label"].as_str().unwrap().to_owned())
            .collect();
        for name in tessera::modules::PRELUDE {
            if !taken.contains(*name) {
                let kind = if name.starts_with(char::is_uppercase) {
                    7
                } else {
                    3
                };
                items.push(item(name, kind, "prelude"));
            }
        }
        for k in tessera::names::keywords() {
            if !taken.contains(k) {
                items.push(item(k, 14, "keyword"));
            }
        }
        items
    }

    /// "Synthesize implementation" for each specified hole the range touches.
    fn hole_actions(&self, uri: &str, requested: &Value) -> Vec<Value> {
        let Some(doc) = self.docs.get(uri) else {
            return vec![];
        };
        let Some(file) = modules::path(uri) else {
            return vec![];
        };
        let edition =
            tessera::modules::source_edition(&file, None).unwrap_or(tessera::modules::EDITION);
        let Ok(module) = tessera::modules::parse_edition(&file, &doc.source, edition) else {
            return vec![];
        };
        let lines = |key: &str| requested[key]["line"].as_u64().map(|l| l as usize);
        let (first, last) = (
            lines("start").unwrap_or(0),
            lines("end").unwrap_or(usize::MAX),
        );
        let mut out = vec![];
        for def in &module.definitions {
            let end = def.body.last().map_or(def.arrow.line, |b| b.line);
            if !def.is_hole() || def.spec.is_none() || def.name.line > last || end < first {
                continue;
            }
            let name = &def.name.text;
            let data = json!({"uri":uri,"hole":name,"version":doc.version});
            let mut action = json!({"title":format!("Synthesize implementation of {name}"),
                "kind":"refactor.rewrite","data":data});
            if !self.resolve_edits {
                match self.fill_hole(uri, name, &data["version"]) {
                    Ok(edit) => action["edit"] = edit,
                    Err(e) => {
                        action["disabled"] = json!({"reason":e.message});
                    }
                }
            }
            out.push(action);
        }
        out
    }

    /// The edit `tessera synth --only NAME --write` would make to the open
    /// buffer, as a workspace edit. Proofs are not checked here.
    fn fill_hole(&self, uri: &str, name: &str, version: &Value) -> Result<Value> {
        let doc = self.document(uri)?;
        if !doc.synced || *version != json!(doc.version) {
            return Err(Error::new(
                -32801,
                "document changed; request the action again".into(),
            ));
        }
        let fail = |e: String| Error::new(-32803, format!("cannot synthesize {name}: {e}"));
        let file = modules::path(uri).ok_or_else(|| fail("save the file first".into()))?;
        let edition = tessera::modules::source_edition(&file, None).map_err(fail)?;
        let module = tessera::modules::parse_edition(&file, &doc.source, edition).map_err(fail)?;
        let def = module.select_spec(Some(name), true).map_err(fail)?;
        let header = def.header().map_err(fail)?;
        let found = tessera::Library::default()
            .synthesize(&header)
            .map_err(fail)?;
        let found = def.fit_candidate(found).map_err(fail)?;
        let (_, edited) = tessera::modules::fill_candidate(&file, &doc.source, Some(name), &found)
            .map_err(fail)?;
        Ok(
            json!({"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},
            "edits":[replacement(&doc.source, &edited)]}]}),
        )
    }

    fn run_test_lens(&self, case: &Value) -> Result<Value> {
        let uri = text(case, "uri")?;
        let doc = self.document(uri)?;
        if case["version"].as_i64() != Some(doc.version) {
            return Err(Error::new(
                -32801,
                "test changed; refresh code lenses".into(),
            ));
        }
        let file = modules::path(uri)
            .ok_or_else(|| Error::params("save the test file once before running tests"))?;
        let mut overlays = std::collections::BTreeMap::new();
        let mut invalid = vec![];
        for (name, buffer) in &self.docs {
            let Some(path) = modules::path(name) else {
                continue;
            };
            if !buffer.synced
                || overlays
                    .insert(path.clone(), buffer.source.clone())
                    .is_some()
            {
                invalid.push(path);
            }
        }
        let mut suite = tessera::modules::Project::tests_from_overlays(&file, overlays)
            .map_err(|e| Error::new(-32001, e))?;
        if invalid.iter().any(|p| suite.project.files.contains_key(p)) {
            return Err(Error::new(
                -32801,
                "conflicting or unsynchronized test buffers".into(),
            ));
        }
        suite.cases.retain(|c| {
            c.file == file
                && json!(c.id.declaration) == case["declaration"]
                && (case.get("row").is_none() || json!(c.id.row) == case["row"])
        });
        if suite.cases.is_empty() {
            return Err(Error::params("unknown test or row"));
        }
        let report = suite.run();
        let rows: Vec<_> = suite
            .cases
            .iter()
            .zip(&report.cases)
            .map(|(c, r)| json!({"line":c.site.line, "result":r}))
            .collect();
        let message = format!(
            "{} passed; {} failed; {} unsupported; {} inconclusive",
            report.passed, report.failed, report.unsupported, report.inconclusive
        );
        Ok(json!({"case":case, "message":message, "rows":rows}))
    }

    fn document(&self, uri: &str) -> Result<&Document> {
        self.docs
            .get(uri)
            .ok_or_else(|| Error::new(-32001, "document is not open".into()))
    }

    pub fn handle(
        &mut self,
        method: &str,
        mut p: Value,
        notification: bool,
        events: &mut Vec<Value>,
    ) -> Result<Value> {
        if method == "exit" && notification {
            self.exit = Some(if self.shutdown {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
            return Ok(Value::Null);
        }
        if self.shutdown {
            return Err(Error::new(-32600, "server has shut down".into()));
        }
        if method == "initialize" && !notification {
            if self.initialized {
                return Err(Error::new(-32600, "already initialized".into()));
            }
            self.initialized = true;
            self.resolve_edits = p["capabilities"]["textDocument"]["codeAction"]["resolveSupport"]
                ["properties"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|p| p == "edit"));
            return Ok(
                json!({"capabilities":{"textDocumentSync":{"openClose":true,"change":2,"save":true},
                "positionEncoding":"utf-16","hoverProvider":true,"documentFormattingProvider":true,
                "definitionProvider":true,"inlayHintProvider":true,
                "completionProvider":{"triggerCharacters":["."]},
                "codeLensProvider":{"resolveProvider":false},
                "semanticTokensProvider":{"legend":semantic::legend(),"full":true},
                "executeCommandProvider":{"commands":["tessera.showTest"]},"referencesProvider":true,"documentHighlightProvider":true,
                 "renameProvider":{"prepareProvider":true},"codeActionProvider":{"codeActionKinds":["quickfix","refactor.rewrite"],"resolveProvider":true},
                  "experimental":{"tesseraStdSource":true,"tesseraDetermine":true,"tesseraView":true,"tesseraViewEdit":true}},
                 "serverInfo":{"name":"tessera","version":env!("CARGO_PKG_VERSION")}}),
            );
        }
        if self.require_init && !self.initialized {
            return Err(Error::new(-32002, "server not initialized".into()));
        }
        let item = &p["textDocument"];
        match method {
            "initialized" | "$/cancelRequest" if notification => Ok(Value::Null),
            "tessera/queryTrace" if !notification => {
                use tessera::observe::{Classification, query::Snapshot};
                if p.as_object().is_none_or(|params| {
                    params
                        .keys()
                        .any(|key| !matches!(key.as_str(), "snapshot" | "salvage"))
                }) {
                    return Err(Error::params("expected snapshot and optional salvage"));
                }
                let salvage = match p.get("salvage") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    _ => return Err(Error::params("expected boolean salvage")),
                };
                let snapshot = Snapshot::read(
                    text(&p, "snapshot")?.as_bytes(),
                    salvage,
                    self.observation_policy,
                    Classification::Public,
                )
                .map_err(Error::params)?;
                serde_json::to_value(snapshot.view())
                    .map_err(|_| Error::new(-32603, "cannot encode trace query".into()))
            }
            "tessera/stdSource" if !notification => {
                let uri = text(&p, "uri")?;
                let source = tessera::modules::std_source(std::path::Path::new(uri))
                    .ok_or_else(|| Error::params("unknown toolchain source URI"))?;
                Ok(json!(source))
            }
            "tessera/determine" if !notification && !item.is_null() => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                if !doc.synced || item.get("version").is_some_and(|v| *v != doc.version) {
                    return Err(Error::new(
                        -32801,
                        "document changed or is out of sync".into(),
                    ));
                }
                let start = edits::offset(&doc.source, &p["range"]["start"])?;
                let end = edits::offset(&doc.source, &p["range"]["end"])?;
                let selected = doc
                    .source
                    .get(start..end)
                    .ok_or_else(|| Error::params("reversed range"))?
                    .trim();
                let expression = p
                    .get("selection")
                    .map(|_| text(&p, "selection"))
                    .transpose()?
                    .unwrap_or(selected);
                let first_line = doc.source[..start].matches('\n').count();
                let last_line =
                    first_line + doc.source[start..end].trim_end().matches('\n').count();
                let edition = modules::path(uri)
                    .map(|path| tessera::modules::source_edition(&path, None))
                    .transpose()?
                    .unwrap_or(tessera::modules::EDITION);
                let module = tessera::modules::parse_edition(uri, &doc.source, edition)?;
                let def = module
                    .definitions
                    .iter()
                    .find(|def| {
                        def.spec.is_some()
                            && def.name.line <= first_line
                            && def.body.last().map_or(def.arrow.line, |line| line.line) >= last_line
                    })
                    .ok_or_else(|| {
                        Error::params("select within one definition with a specification")
                    })?;
                super::determination(def, expression, &p, || {
                    if let Some(path) = modules::path(uri) {
                        self.project(&path)
                    } else {
                        tessera::modules::Project::from_stdin(doc.source.clone())
                    }
                })
            }
            "shutdown" if !notification => {
                self.shutdown = true;
                Ok(Value::Null)
            }
            "textDocument/didOpen" | "textDocument/didChange" if notification => {
                let uri = text(item, "uri")?;
                let version = item["version"]
                    .as_i64()
                    .ok_or_else(|| Error::params("expected document version"))?;
                let embedded = tessera::modules::std_source(std::path::Path::new(uri));
                let source = if method == "textDocument/didOpen" {
                    if self.docs.contains_key(uri) {
                        return Err(Error::params("document already open"));
                    }
                    match embedded {
                        Some(source) => source.into(),
                        None => text(item, "text")?.into(),
                    }
                } else if embedded.is_some() {
                    return Ok(Value::Null);
                } else {
                    let doc = self.document(uri)?;
                    if version <= doc.version {
                        return Ok(Value::Null);
                    }
                    let changes = &p["contentChanges"];
                    let update = if !doc.synced && changes[0].get("range").is_some() {
                        Err(Error::params(
                            "send a full document change to resynchronize",
                        ))
                    } else {
                        edits::apply(&doc.source, changes)
                    };
                    match update {
                        Ok(s) => s,
                        Err(e) => {
                            let doc = self.docs.get_mut(uri).unwrap();
                            doc.valid = false;
                            doc.synced = false;
                            doc.version = version;
                            events.push(diagnostics(uri, version, vec![issue("", e.message, 1)]));
                            self.refresh_modules(Some(uri), events);
                            return Ok(Value::Null);
                        }
                    }
                };
                events.push(self.update(uri, source, version));
                self.refresh_modules(Some(uri), events);
                Ok(Value::Null)
            }
            "textDocument/didClose" if notification => {
                let uri = text(item, "uri")?;
                if let Some(doc) = self.docs.remove(uri) {
                    self.view_edit.close(uri);
                    self.preview.clear(uri);
                    if let Some(id) = doc.last {
                        self.engine.close(id)?;
                    }
                    events.push(diagnostics(uri, doc.version, vec![]));
                    self.refresh_modules(Some(uri), events);
                }
                Ok(Value::Null)
            }
            "textDocument/didSave"
            | "workspace/didChangeWatchedFiles"
            | "workspace/didRenameFiles"
            | "workspace/didDeleteFiles"
            | "workspace/didCreateFiles"
                if notification =>
            {
                self.refresh_modules(None, events);
                Ok(Value::Null)
            }
            "textDocument/hover" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let at = edits::offset(&doc.source, &p["position"])?;
                // Documentation for the definition named under the cursor comes first.
                let (line, col) = byte_column(&doc.source, &p["position"])?;
                let symbol = tessera::names::at(&doc.source, doc.language, line, col);
                let word =
                    word_at(&doc.source, at).or_else(|| symbol.as_ref().map(|s| s.name.as_str()));
                let docs = tessera::source::split(&doc.source)
                    .map(|s| s.docs)
                    .unwrap_or_default();
                let mut note = docs
                    .iter()
                    .find(|d| word == Some(d.name.as_str()))
                    .map_or(String::new(), |d| format!("{}\n\n", d.text));
                if let Some(answer) = self.scenario_hover(uri, line, col, symbol.as_ref()) {
                    return Ok(answer);
                }
                if let Some(answer) = self.import_at(uri, line, col, true) {
                    return Ok(answer);
                }
                if symbol.is_none()
                    && let Some(name) = word
                    && (tessera::modules::PRELUDE.contains(&name)
                        || !name.starts_with(char::is_alphabetic))
                {
                    for primitive in tessera::catalogue::find(name) {
                        note.push_str(&primitive.describe());
                        note.push_str("\n\n");
                    }
                }
                let here: Vec<&str> = doc
                    .failures
                    .iter()
                    .filter(|(l, _)| *l == line)
                    .map(|(_, what)| what.as_str())
                    .collect();
                if !here.is_empty() {
                    note = format!("Can fail on this line:\n  {}\n\n{note}", here.join("\n  "));
                }
                if let Some(ty) = symbol.as_ref().and_then(|s| binding_type(doc, s)) {
                    note = format!("{} : {ty}\n\n{note}", word.unwrap_or(""));
                }
                if !doc.valid && doc.summary.is_none() && note.is_empty() {
                    return Ok(Value::Null);
                }
                let summary = doc.summary.as_deref().unwrap_or("");
                let body = if doc.valid {
                    let id = doc.last.unwrap();
                    let g = self.engine.get(id)?.graph()?;
                    format!(
                        "{summary}{}Revision {id}\n{}{}{}",
                        if summary.is_empty() { "" } else { "\n\n" },
                        g.signature(),
                        g.analyze_static(),
                        g.plan(false)
                    )
                } else {
                    summary.to_owned()
                };
                Ok(json!({"contents":{"kind":"plaintext","value":format!("{note}{body}")}}))
            }
            "textDocument/formatting" if !notification => {
                let doc = self.document(text(item, "uri")?)?;
                let Ok(formatted) = tessera::format::format_file(&doc.source, doc.language) else {
                    return Ok(json!([]));
                };
                if formatted == doc.source {
                    return Ok(json!([]));
                }
                let line = doc.source.matches('\n').count();
                let tail = doc.source.rsplit('\n').next().unwrap_or("");
                let end = json!({"line":line,"character":tail.encode_utf16().count()});
                Ok(
                    json!([{"range":{"start":{"line":0,"character":0},"end":end},
                    "newText":formatted}]),
                )
            }
            "textDocument/definition"
            | "textDocument/references"
            | "textDocument/documentHighlight"
            | "textDocument/prepareRename"
                if !notification =>
            {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let (line, col) = byte_column(&doc.source, &p["position"])?;
                if method == "textDocument/definition"
                    && let Some(answer) = self.import_at(uri, line, col, false)
                {
                    return Ok(answer);
                }
                let Some(symbol) = tessera::names::at(&doc.source, doc.language, line, col) else {
                    return Ok(Value::Null);
                };
                let src = &doc.source;
                Ok(match method {
                    "textDocument/definition" => {
                        json!({"uri":uri,"range":range(src, symbol.declaration)})
                    }
                    "textDocument/references" => {
                        let all = p["context"]["includeDeclaration"].as_bool().unwrap_or(true);
                        // A public definition: every importer in the package.
                        if let Some(sites) = self.package_sites(uri, &symbol, None) {
                            let sites = sites.map_err(|e| Error::new(-32803, e))?;
                            let mut out = vec![];
                            for s in &sites {
                                for sp in &s.spans {
                                    if all || s.uri != uri || *sp != symbol.declaration {
                                        out.push(
                                            json!({"uri":s.uri,"range":range(&s.source, *sp)}),
                                        );
                                    }
                                }
                            }
                            return Ok(json!(out));
                        }
                        let spans = if all {
                            symbol.occurrences()
                        } else {
                            symbol.references.clone()
                        };
                        json!(
                            spans
                                .into_iter()
                                .map(|sp| json!({"uri":uri,"range":range(src, sp)}))
                                .collect::<Vec<_>>()
                        )
                    }
                    "textDocument/documentHighlight" => json!(
                        symbol
                            .occurrences()
                            .into_iter()
                            .map(|sp| json!({"range":range(src, sp),
                            "kind": if sp == symbol.declaration { 3 } else { 2 }}))
                            .collect::<Vec<_>>()
                    ),
                    _ => {
                        let here = symbol
                            .occurrences()
                            .into_iter()
                            .find(|sp| sp.line == line && sp.start <= col && col <= sp.end)
                            .unwrap();
                        json!({"range":range(src, here),"placeholder":symbol.name})
                    }
                })
            }
            "textDocument/completion" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let (line, col) = byte_column(&doc.source, &p["position"])?;
                Ok(json!(self.completions(
                    uri,
                    (&doc.source, doc.language),
                    line,
                    col
                )))
            }
            "textDocument/inlayHint" if !notification => {
                let doc = self.document(text(item, "uri")?)?;
                let lines: Vec<&str> = doc.source.lines().collect();
                let mut hints = vec![];
                for symbol in tessera::names::symbols(&doc.source, doc.language) {
                    let Some(ty) = binding_type(doc, &symbol) else {
                        continue;
                    };
                    let d = symbol.declaration;
                    if lines[d.line][d.end..].trim_start().starts_with(':') {
                        continue;
                    }
                    // A written signature already gives these types.
                    if symbol.kind != tessera::names::Kind::Binding && signed(&lines, d.line) {
                        continue;
                    }
                    // Parameters: `f(xs: T)`. Bindings and definitions: `name: T ←`
                    // or `f(xs): T ←`, just before the arrow.
                    let col = if symbol.kind == tessera::names::Kind::Parameter {
                        d.end
                    } else {
                        let text = lines[d.line];
                        text.find('←').map_or(d.end, |a| text[..a].trim_end().len())
                    };
                    let character = lines[d.line][..col].encode_utf16().count();
                    hints.push(json!({"position":{"line":d.line,"character":character},
                        "label":format!(": {ty}"),"kind":1,"paddingRight":true}));
                }
                // Where the line can still fail, at its end.
                let mut seen = vec![];
                for (line, _) in &doc.failures {
                    if seen.contains(line) || *line >= lines.len() {
                        continue;
                    }
                    seen.push(*line);
                    // Group checks of one kind; name the operations when a
                    // kind repeats: `finite arithmetic: ys − μ, (ys − μ)²`.
                    let mut kinds: Vec<(&str, Vec<&str>)> = vec![];
                    for (_, w) in doc.failures.iter().filter(|(l, _)| l == line) {
                        let (operation, what) = w.split_once(": ").unwrap_or(("", w));
                        match kinds.iter_mut().find(|(kind, _)| *kind == what) {
                            Some((_, operations)) => operations.push(operation),
                            None => kinds.push((what, vec![operation])),
                        }
                    }
                    let what: Vec<String> = kinds
                        .iter()
                        .map(|(kind, operations)| match operations.as_slice() {
                            [_] => (*kind).to_owned(),
                            _ => format!("{kind}: {}", operations.join(", ")),
                        })
                        .collect();
                    let character = lines[*line].encode_utf16().count();
                    hints.push(json!({"position":{"line":line,"character":character},
                        "label":format!("can fail: {}", what.join("; ")),"paddingLeft":true}));
                }
                Ok(json!(hints))
            }
            "textDocument/rename" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let (line, col) = byte_column(&doc.source, &p["position"])?;
                let new = text(&p, "newName")?;
                if let Some(symbol) = tessera::names::at(&doc.source, doc.language, line, col)
                    && new != symbol.name
                    && let Some(sites) = self.package_sites(uri, &symbol, Some(new))
                {
                    let sites = sites.map_err(|e| Error::new(-32803, e))?;
                    let changes: Vec<Value> = sites
                        .iter()
                        .map(|s| {
                            let edits: Vec<Value> = s
                                .spans
                                .iter()
                                .map(|sp| json!({"range":range(&s.source, *sp),"newText":new}))
                                .collect();
                            json!({"textDocument":{"uri":s.uri,"version":s.version},"edits":edits})
                        })
                        .collect();
                    return Ok(json!({ "documentChanges": changes }));
                }
                let (symbol, _) = tessera::names::rename(&doc.source, doc.language, line, col, new)
                    .map_err(|e| Error::new(-32803, e))?;
                let edits: Vec<Value> = tessera::names::edits(&doc.source, &symbol, new)
                    .into_iter()
                    .map(|(sp, text)| json!({"range":range(&doc.source, sp),"newText":text}))
                    .collect();
                Ok(
                    json!({"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},
                    "edits":edits}]}),
                )
            }
            "textDocument/codeAction" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let only = p["context"]["only"].as_array();
                let rewrite = only.is_none_or(|kinds| {
                    kinds
                        .iter()
                        .any(|k| k == "refactor" || k == "refactor.rewrite")
                });
                let holes = if rewrite {
                    self.hole_actions(uri, &p["range"])
                } else {
                    vec![]
                };
                // Module files, where holes live, have no revision graph.
                if !doc.valid {
                    let mut fixes =
                        if only.is_none_or(|kinds| kinds.iter().any(|k| k == "quickfix")) {
                            let mut fixes = normalization_actions(doc, uri, &p["range"])?;
                            fixes.extend(precondition_actions(doc, uri, &p["range"]));
                            fixes
                        } else {
                            vec![]
                        };
                    fixes.extend(holes);
                    return Ok(json!(fixes));
                }
                if only.is_some_and(|kinds| {
                    !kinds
                        .iter()
                        .any(|k| k == "refactor" || k == "refactor.rewrite")
                }) {
                    return Ok(json!([]));
                }
                let graph = self.engine.get(doc.last.unwrap())?.graph()?;
                let Ok(s) = graph.suggest() else {
                    return Ok(json!([]));
                };
                if s.promises.is_empty() {
                    return Ok(json!([]));
                }
                let newline = if doc.source.contains("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                let header = s.promises.join(newline) + newline;
                // Keep the edit versioned and previewable; never add input guards.
                let candidate = tessera::parse(&format!("{header}{}", doc.source))?;
                candidate.preserve(graph)?;
                let zero = json!({"line":0,"character":0});
                Ok(
                    json!([{"title":"Add inferred output promises","kind":"refactor.rewrite",
                    "edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":doc.version},
                        "edits":[{"range":{"start":zero,"end":zero},"newText":header}]}]}}]),
                )
            }
            "textDocument/semanticTokens/full" if !notification => {
                let doc = self.document(text(item, "uri")?)?;
                Ok(json!({ "data": semantic::tokens(&doc.source, doc.language) }))
            }
            "textDocument/codeLens" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                Ok(json!(test_lenses(uri, &doc.source, doc.version)))
            }
            "workspace/executeCommand" if !notification => {
                if text(&p, "command")? != "tessera.showTest" {
                    return Err(Error::params("unknown command"));
                }
                self.run_test_lens(&p["arguments"][0])
            }
            "codeAction/resolve" if !notification => {
                let mut action = p;
                if action["data"]["hole"].is_string() {
                    let uri = text(&action["data"], "uri")?.to_owned();
                    let name = text(&action["data"], "hole")?.to_owned();
                    action["edit"] = self.fill_hole(&uri, &name, &action["data"]["version"])?;
                }
                Ok(action)
            }
            "tessera/prepareViewEdit" | "tessera/applyViewEdit" if !notification => {
                self.review_view_edit(method, &p)
            }
            "tessera/view" if !notification => self.authoring_view(&p),
            "tessera/viewDelta" if !notification => self.view_delta(&p),
            "tessera/preview" if !notification && self.require_init => self.preview(&p),
            m if m.starts_with("tessera/") => {
                if let Some(uri) = p.get("uri") {
                    if p.get("revision").is_some() {
                        return Err(Error::params("use uri or revision"));
                    }
                    let uri = uri
                        .as_str()
                        .ok_or_else(|| Error::params("expected string uri"))?;
                    let doc = self.document(uri)?;
                    if !doc.valid {
                        return Err(Error::new(
                            -32001,
                            "current document has no valid graph".into(),
                        ));
                    }
                    if p.get("version").is_some() && p["version"] != doc.version {
                        return Err(Error::new(-32801, "document changed".into()));
                    }
                    p["revision"] = json!(doc.last);
                }
                if matches!(m, "tessera/close" | "tessera/release") {
                    let id = number(&p, "revision")?;
                    for doc in self.docs.values() {
                        if let Some(last) = doc.last
                            && (id == last
                                || (m == "tessera/close" && self.engine.same_family(id, last)?))
                        {
                            return Err(Error::params(
                                "close the document through textDocument/didClose",
                            ));
                        }
                    }
                }
                self.engine.call(m, &p)
            }
            _ => Err(Error::method(method)),
        }
    }
}
