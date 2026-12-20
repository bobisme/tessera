use super::{Error, Result, edits, engine::Engine, number, text};
use serde_json::{Value, json};
use std::{collections::HashMap, process::ExitCode};
use tessera::Safety;
mod modules;

struct Document {
    version: i64,
    source: String,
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
            && matches!(first, Some("pub" | "use" | "type" | "test" | "property")))
            || (l.starts_with(char::is_whitespace)
                && (matches!(first, Some("spec" | "effects" | "←"))
                    || first.is_some_and(|w| w.starts_with(':'))))
    })
}

fn frontend(code: &str) -> Frontend {
    if module_syntax(code) || tessera::modules::has_interface(code) {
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
    engine: Engine,
    docs: HashMap<String, Document>,
    require_init: bool,
    initialized: bool,
    shutdown: bool,
    pub exit: Option<ExitCode>,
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
    tessera::source::scan(source)
        .tokens
        .into_iter()
        .find(|t| t.kind == tessera::source::Kind::Name && t.span.start <= at && at <= t.span.end)
        .map(|t| &source[t.span])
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

fn parse_diagnostics(source: &str, message: String, issues: &mut Vec<Value>) {
    let tree = tessera::syntax_tree::parse(source);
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

// The inferred type of a declared name, when the parser recorded it.
fn binding_type(doc: &Document, symbol: &tessera::names::Symbol) -> Option<String> {
    let line = symbol.declaration.line + 1;
    doc.bindings
        .iter()
        .find(|(n, l, _)| *n == symbol.name && *l == line)
        .map(|(_, _, t)| t.clone())
}

fn diagnostics(uri: &str, version: i64, issues: Vec<Value>) -> Value {
    json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics",
        "params":{"uri":uri,"version":version,"diagnostics":issues}})
}

impl Server {
    pub fn new(require_init: bool) -> Self {
        Self {
            engine: Engine::default(),
            docs: HashMap::new(),
            require_init,
            initialized: false,
            shutdown: false,
            exit: None,
        }
    }

    fn update(&mut self, uri: &str, source: String, version: i64) -> Value {
        let previous = self.docs.get(uri).and_then(|d| d.last);
        let mut issues = vec![];
        let mut doc = Document {
            source,
            version,
            last: previous,
            valid: false,
            synced: true,
            summary: None,
            bindings: vec![],
            module: None,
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
        // Lexical problems point at the exact opener or character.
        let scanned = tessera::source::scan(&doc.source);
        for p in &scanned.problems {
            issues.push(source_diagnostic(&doc.source, p));
        }
        if !scanned.problems.is_empty() {
            self.docs.insert(uri.into(), doc);
            return diagnostics(uri, version, issues);
        }
        for warning in tessera::modules::prelude_warnings(&doc.source) {
            let site = warning.site;
            let span = tessera::names::Span {
                line: site.line,
                start: site.start,
                end: site.end,
            };
            issues.push(json!({"range":range(&doc.source, span),
                "severity":2,"source":"tessera","message":warning.message}));
        }
        for (span, message) in tessera::names::confusables(&doc.source) {
            issues.push(json!({"range":range(&doc.source, span),"severity":2,
                "source":"tessera","message":message}));
        }
        let code = match tessera::source::strip(&doc.source) {
            Ok(code) => code,
            Err(e) => {
                parse_diagnostics(&doc.source, e, &mut issues);
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
        };
        match frontend(&code) {
            Frontend::Graph => {}
            Frontend::Module => {
                let module = tessera::modules::parse_edition(uri, &doc.source, edition);
                // A module header can parse while its body is still being
                // typed. The shared tree reports insertion points for missing
                // syntax without requiring the body to be executable.
                let tree = tessera::syntax_tree::parse(&doc.source);
                let syntax: Vec<_> = tree
                    .problems
                    .iter()
                    .filter(|p| module.is_err() || p.at == p.end)
                    .map(|p| source_diagnostic(&doc.source, p))
                    .collect();
                if !syntax.is_empty() {
                    issues.extend(syntax);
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
                if tessera::modules::has_interface(&code) && modules::path(uri).is_some() {
                    doc.module = Some(modules::State::new(issues.clone()));
                }
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
            Frontend::Composite => {
                match tessera::composite::Program::parse(&code) {
                    Ok(_) => {
                        doc.summary = Some(types(&code).unwrap_or_default());
                        doc.bindings = tessera::types::bindings(&code).unwrap_or_default();
                    }
                    Err(e) => parse_diagnostics(&doc.source, e, &mut issues),
                }
                self.docs.insert(uri.into(), doc);
                return diagnostics(uri, version, issues);
            }
        }
        match self.engine.parse(previous, doc.source.clone(), None) {
            Ok(id) => {
                let analysis = self.engine.get(id).unwrap().graph.analyze();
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
                // Document snapshots are transient. Keep the accepted head
                // and explicit speculative branches, retire the old buffer.
                if let Some(old) = previous {
                    let _ = self.engine.forget(old);
                }
            }
            Err(err) => parse_diagnostics(&doc.source, err.message, &mut issues),
        }
        self.docs.insert(uri.into(), doc);
        diagnostics(uri, version, issues)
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
            return Ok(
                json!({"capabilities":{"textDocumentSync":{"openClose":true,"change":2,"save":true},
                "positionEncoding":"utf-16","hoverProvider":true,"documentFormattingProvider":true,
                "definitionProvider":true,"inlayHintProvider":true,"referencesProvider":true,"documentHighlightProvider":true,
                 "renameProvider":{"prepareProvider":true},"codeActionProvider":{"codeActionKinds":["quickfix","refactor.rewrite"]},
                  "experimental":{"tesseraStdSource":true,"tesseraDetermine":true}},
                 "serverInfo":{"name":"tessera","version":env!("CARGO_PKG_VERSION")}}),
            );
        }
        if self.require_init && !self.initialized {
            return Err(Error::new(-32002, "server not initialized".into()));
        }
        let item = &p["textDocument"];
        match method {
            "initialized" | "$/cancelRequest" if notification => Ok(Value::Null),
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
                let symbol = tessera::names::at(&doc.source, line, col);
                let word =
                    word_at(&doc.source, at).or_else(|| symbol.as_ref().map(|s| s.name.as_str()));
                let docs = tessera::source::split(&doc.source)
                    .map(|s| s.docs)
                    .unwrap_or_default();
                let mut note = docs
                    .iter()
                    .find(|d| word == Some(d.name.as_str()))
                    .map_or(String::new(), |d| format!("{}\n\n", d.text));
                if let Some(answer) = self.import_at(uri, line, col, true) {
                    return Ok(answer);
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
                    let g = &self.engine.get(id)?.graph;
                    format!(
                        "{summary}{}Revision {id}\n{}{}",
                        if summary.is_empty() { "" } else { "\n\n" },
                        g.requirements(),
                        g.plan(false)
                    )
                } else {
                    summary.to_owned()
                };
                Ok(json!({"contents":{"kind":"plaintext","value":format!("{note}{body}")}}))
            }
            "textDocument/formatting" if !notification => {
                let doc = self.document(text(item, "uri")?)?;
                let Ok(formatted) = tessera::format::format(&doc.source) else {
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
                let Some(symbol) = tessera::names::at(&doc.source, line, col) else {
                    return Ok(Value::Null);
                };
                let src = &doc.source;
                Ok(match method {
                    "textDocument/definition" => {
                        json!({"uri":uri,"range":range(src, symbol.declaration)})
                    }
                    "textDocument/references" => {
                        let all = p["context"]["includeDeclaration"].as_bool().unwrap_or(true);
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
            "textDocument/inlayHint" if !notification => {
                let doc = self.document(text(item, "uri")?)?;
                let lines: Vec<&str> = doc.source.lines().collect();
                let mut hints = vec![];
                for symbol in tessera::names::symbols(&doc.source) {
                    let Some(ty) = binding_type(doc, &symbol) else {
                        continue;
                    };
                    let d = symbol.declaration;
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
                Ok(json!(hints))
            }
            "textDocument/rename" if !notification => {
                let uri = text(item, "uri")?;
                let doc = self.document(uri)?;
                let (line, col) = byte_column(&doc.source, &p["position"])?;
                let new = text(&p, "newName")?;
                let (symbol, _) = tessera::names::rename(&doc.source, line, col, new)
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
                if !doc.valid {
                    let fixes = if only.is_none_or(|kinds| kinds.iter().any(|k| k == "quickfix")) {
                        normalization_actions(doc, uri, &p["range"])?
                    } else {
                        vec![]
                    };
                    return Ok(json!(fixes));
                }
                if only.is_some_and(|kinds| {
                    !kinds
                        .iter()
                        .any(|k| k == "refactor" || k == "refactor.rewrite")
                }) {
                    return Ok(json!([]));
                }
                let graph = &self.engine.get(doc.last.unwrap())?.graph;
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
            m if m.starts_with("tessera/") => {
                if let Some(uri) = p.get("uri") {
                    if p.get("revision").is_some() {
                        return Err(Error::params("use uri or revision"));
                    }
                    let doc = self.document(
                        uri.as_str()
                            .ok_or_else(|| Error::params("expected string uri"))?,
                    )?;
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
