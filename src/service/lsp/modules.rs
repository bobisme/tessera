//! File-backed modules share the CLI's offline resolver. A buffer shadows
//! disk contents only at its canonical path, including across re-exports.
use super::{Server, diagnostics, issue, range};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tessera::language::Language;
use tessera::modules::{Fragment, Project, Selection, Target, Workspace};
use tessera::names::{self, Kind, Span, Symbol};

pub(super) struct State {
    base: Vec<Value>,
    published: Vec<Value>,
    dependencies: Option<BTreeSet<PathBuf>>,
    /// Whether `base` has syntax errors.
    broken: bool,
}
impl State {
    /// The state of a file whose syntax errors are known.
    pub(super) fn broken(base: Vec<Value>) -> Self {
        Self {
            broken: true,
            ..Self::new(base)
        }
    }

    pub(super) fn new(base: Vec<Value>) -> Self {
        Self {
            published: base.clone(),
            base,
            dependencies: None,
            broken: false,
        }
    }
}

pub(super) fn path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    if !raw.starts_with('/') {
        return None;
    }
    let mut bytes = vec![];
    let mut iter = raw.bytes();
    while let Some(b) = iter.next() {
        bytes.push(if b == b'%' {
            let hi = (iter.next()? as char).to_digit(16)?;
            let lo = (iter.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        });
    }
    let file = PathBuf::from(String::from_utf8(bytes).ok()?)
        .canonicalize()
        .ok()?;
    // A checkout's `stdlib/1` sources are the toolchain package.
    if let Some((edition, embedded)) = tessera::modules::std_embedded_path(&file) {
        *STD_CHECKOUT.lock().unwrap() = Some(edition);
        return Some(embedded);
    }
    Some(file)
}

/// Types of `def` and of the values its linked program names in `file`, as
/// (name, one-based line, type).
fn types(
    linked: &tessera::modules::Linked,
    file: &Path,
    def: &tessera::modules::Definition,
) -> Vec<(String, usize, String)> {
    let mut found = vec![];
    if !def.signature.is_empty() {
        let parts: Vec<&str> = def
            .signature
            .iter()
            .map(|part| part.text.as_str())
            .collect();
        let signature = parts.join(" ");
        let ty = signature.trim_start_matches(':').trim().to_owned();
        found.push((def.name.text.clone(), def.name.line + 1, ty));
    }
    let values = linked.bindings().unwrap_or_default();
    found.extend(values.into_iter().filter_map(|(name, line, ty)| {
        let (origin, line) = linked.origin(line)?;
        (origin == file).then_some((name, line, ty))
    }));
    found
}

/// Types in a typed array program that has no file yet, or its error.
/// Package analysis needs a file; other unsaved modules are left alone.
pub(super) fn unsaved(source: &str) -> Result<Vec<(String, usize, String)>, Vec<String>> {
    let one = |e: String| {
        let e = e.replace("restricted.tes:", "");
        if e.starts_with(|c: char| c.is_ascii_digit()) {
            format!("line {e}")
        } else {
            e
        }
    };
    let authored = |report: String| -> Vec<String> {
        let errors = tessera::modules::errors::separate(&report).0;
        errors.into_iter().map(one).collect()
    };
    let module = tessera::modules::parse("restricted.tes", source).map_err(authored)?;
    if module.imports.iter().any(|i| i.path[0].text != "std")
        || module.definitions.iter().any(|def| def.is_hole())
    {
        return Ok(vec![]);
    }
    let project = Project::from_restricted_source(source.into()).map_err(authored)?;
    let entry = project.workspace.entry.clone();
    let Some(def) = project.entry_definition(None) else {
        return Ok(vec![]);
    };
    for found in project.check_scalar_contracts(&entry) {
        if found.failed() {
            let (line, name) = (found.line, &found.definition);
            return Err(vec![format!("line {line}: {name}: {}", found.message())]);
        }
    }
    let all = |first| authored(crate::checking::all_of_file(&project, &entry, first));
    let linked = project.link().map_err(all)?;
    if linked.requires_linked_scalars()
        || !tessera::composite::Program::uses_extensions(&linked.source)
    {
        return Ok(vec![]);
    }
    linked
        .composite_program()
        .map_err(|e| all(linked.diagnostic(e)))?;
    Ok(types(&linked, &entry, def))
}

/// The sites of one name in one file, for package-wide references and rename.
pub(super) struct Sites {
    pub uri: String,
    /// None for a file that is not open in the editor.
    pub version: Option<i64>,
    pub source: String,
    pub spans: Vec<Span>,
}

/// Replace each span of `source` with `new`.
fn apply(source: &str, spans: &[Span], new: &str) -> String {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let mut out = source.to_owned();
    let mut spans = spans.to_vec();
    spans.sort_by_key(|s| std::cmp::Reverse(*s));
    for s in spans {
        let base = starts[s.line];
        out.replace_range(base + s.start..base + s.end, new);
    }
    out
}

/// Which module's exports to list for completion.
#[derive(Clone, Copy)]
pub(super) enum Export<'a> {
    /// After `alias.` where `use m as alias`.
    Namespace(&'a str),
    /// Inside the parenthesized list of the `use` on this zero-based line.
    Import(usize),
}

/// The `stdlib/<edition>` directory of the last standard library source
/// opened from a checkout, used to turn embedded identities back into files.
static STD_CHECKOUT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// The checkout file for an embedded standard library identity, if one is open.
fn std_checkout_file(embedded: &Path) -> Option<PathBuf> {
    let edition = STD_CHECKOUT.lock().unwrap().clone()?;
    tessera::modules::std_disk_path(&edition, embedded).filter(|file| file.is_file())
}

fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
    let checkout = std_checkout_file(path);
    let path = checkout.as_deref().unwrap_or(path);
    let mut uri = "file://".to_owned();
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            write!(uri, "%{b:02X}").unwrap();
        }
    }
    uri
}

impl Server {
    pub(super) fn project(&self, entry: &Path) -> Result<Project, String> {
        self.load(entry, false)
    }

    /// Every module of the package that owns `entry`, not just the ones the
    /// entry reaches, so importers are included.
    fn package(&self, entry: &Path) -> Result<Project, String> {
        self.load(entry, true)
    }

    fn load(&self, entry: &Path, whole: bool) -> Result<Project, String> {
        let workspace = Workspace::discover(entry)?;
        let mut overlays = std::collections::BTreeMap::new();
        let mut checkout = std::collections::BTreeMap::new();
        // Editing the standard library: its other modules come from the same
        // checkout, not from the copy embedded when this server was built.
        if let Some(edition) = STD_CHECKOUT.lock().unwrap().clone()
            && tessera::modules::std_source(entry).is_some()
        {
            let mut dirs = vec![edition];
            while let Some(dir) = dirs.pop() {
                for item in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let file = item.path();
                    if file.is_dir() {
                        dirs.push(file);
                    } else if let Some((_, embedded)) = tessera::modules::std_embedded_path(&file)
                        && let Ok(text) = std::fs::read_to_string(&file)
                    {
                        checkout.insert(embedded, text);
                    }
                }
            }
        }
        let mut unsynced = BTreeSet::new();
        for (uri, doc) in &self.docs {
            let Some(file) = path(uri) else {
                continue;
            };
            if !workspace
                .packages
                .values()
                .any(|p| file.starts_with(&p.source))
            {
                continue;
            }
            if !doc.synced {
                unsynced.insert(file.clone());
            }
            if overlays.insert(file, doc.source.clone()).is_some() {
                return Err("conflicting buffers for one module".into());
            }
        }
        for (file, text) in checkout {
            overlays.entry(file).or_insert(text);
        }
        let project = if whole {
            Project::package_from_overlays(workspace, overlays)?
        } else {
            Project::from_overlays(workspace, overlays)?
        };
        if let Some(path) = unsynced.iter().find(|p| project.files.contains_key(*p)) {
            return Err(format!("{}: document out of sync", path.display()));
        }
        Ok(project)
    }

    pub(super) fn refresh_modules(&mut self, changed: Option<&str>, events: &mut Vec<Value>) {
        let changed_file = changed.and_then(path);
        let mut uris = self
            .docs
            .iter()
            .filter_map(|(uri, doc)| {
                let state = doc.module.as_ref()?;
                if !doc.synced {
                    return None;
                }
                if changed != Some(uri.as_str())
                    && let (Some(file), Some(deps)) = (&changed_file, &state.dependencies)
                    && !deps.contains(file)
                {
                    return None;
                }
                Some(uri.clone())
            })
            .collect::<Vec<_>>();
        uris.sort();
        for uri in uris {
            let Some(entry) = path(&uri) else {
                continue;
            };
            let mut deps = None;
            let mut sites = vec![];
            let mut bindings = vec![];
            let mut hidden = vec![];
            let mut unchecked = vec![];
            let mut contracts = vec![];
            let text = self.docs[&uri].source.clone();
            let result = self.project(&entry).and_then(|project| {
                deps = Some(project.files.keys().cloned().collect());
                let selected = project.entry_definition(None);
                // Standard library definitions are generic or lower built-ins
                // at their call sites, so only resolution applies here.
                let definitions = if tessera::modules::std_source(&entry).is_some() {
                    &[][..]
                } else {
                    &project.files[&entry].module.definitions[..]
                };
                use tessera::modules::Checked;
                let mut call_sites = tessera::modules::CallSites::default();
                let check = || {
                    for def in definitions {
                        if def.is_hole() || def.is_type_declaration() {
                            continue;
                        }
                        if def.name.text != "main" && project.check_symbolic_helper(&entry, def)? {
                            continue;
                        }
                        if def.name.text != "main" && project.provider_helper(&entry, def)? {
                            continue;
                        }
                        if project
                            .check_function_helper(&entry, def, &mut call_sites)?
                            .is_some()
                        {
                            continue;
                        }
                        if !selected.is_some_and(|entry| entry.name == def.name)
                            && project.is_row_template(&entry, def)
                        {
                            continue;
                        }
                        if (!selected.is_some_and(|entry| entry.name == def.name)
                            || def.arguments().is_some_and(|count| count != 1))
                            && call_sites.defer(&project, &entry, def)
                        {
                            continue;
                        }
                        let linked = project.link_definition(&entry, def)?;
                        if let Some(plan) = linked.ordered_plan()? {
                            call_sites.checked(&linked, Checked::Ordered(&plan));
                            continue;
                        }
                        if linked.requires_linked_scalars()
                            || !tessera::report_header(&linked.source)
                                && tessera::composite::Program::uses_extensions(&linked.source)
                        {
                            let program = linked
                                .composite_program()
                                .map_err(|e| linked.diagnostic(e))?;
                            call_sites.checked(&linked, Checked::Composite(&program));
                        } else {
                            let graph =
                                tessera::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
                            let name = tessera::names::Span {
                                line: def.name.line,
                                start: def.name.start,
                                end: def.name.end,
                            };
                            call_sites.checked(&linked, Checked::Vector(&graph));
                            for found in tessera::lint::checked_hidden_preconditions(
                                &project, &entry, &text, def, &graph,
                            ) {
                                hidden.push((name, found));
                            }
                        }
                        // Report on this file's own lines, not on imported helpers.
                        for found in types(&linked, &entry, def) {
                            if !bindings.contains(&found) {
                                bindings.push(found);
                            }
                        }
                        for (line, what) in linked.failure_sites_at_calls().unwrap_or_default() {
                            if let Some((file, original)) = linked.origin(line)
                                && file == entry
                                && let Some(at) = original.checked_sub(1)
                                && !sites.contains(&(at, what.clone()))
                            {
                                sites.push((at, what));
                            }
                        }
                    }
                    if !definitions.is_empty() {
                        contracts = project.check_scalar_contracts(&entry);
                    }
                    for helper in call_sites.finish() {
                        use tessera::modules::{HelperOutcome, unchecked_helper};
                        match helper.outcome {
                            HelperOutcome::Checked => {}
                            HelperOutcome::Unchecked => {
                                unchecked.push((helper.line, unchecked_helper(&helper)));
                            }
                            HelperOutcome::Failed(error) => return Err(error),
                        }
                    }
                    Ok(())
                };
                check().map_err(|first| crate::checking::all_of_file(&project, &entry, first))
            });
            let doc = self.docs.get_mut(&uri).unwrap();
            doc.failures = if result.is_ok() { sites } else { vec![] };
            doc.bindings = if result.is_ok() { bindings } else { vec![] };
            doc.hidden = if result.is_ok() { hidden } else { vec![] };
            let warnings: Vec<Value> = doc
                .hidden
                .iter()
                .map(|(name, found)| super::hidden_diagnostic(&doc.source, *name, found))
                .collect();
            let state = doc.module.as_mut().unwrap();
            state.dependencies = deps;
            let mut issues = state.base.clone();
            issues.extend(warnings);
            if result.is_ok() {
                for (line, message) in unchecked {
                    issues.push(issue(&doc.source, format!("line {line}: {message}"), 3));
                }
                for found in contracts {
                    let severity = if found.failed() { 1 } else { 3 };
                    let (line, name) = (found.line, &found.definition);
                    let text = format!("line {line}: {name}: {}", found.message());
                    issues.push(issue(&doc.source, text, severity));
                }
            }
            // An editor marks each error, so the count and the hint are left out.
            let errors = result
                .err()
                .map(|report| tessera::modules::errors::separate(&report).0);
            for message in errors.into_iter().flatten() {
                let location = message
                    .strip_prefix(&format!("{}:", entry.display()))
                    .unwrap_or("");
                let line = location
                    .trim_start_matches("line ")
                    .split(':')
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(1);
                // The syntax tree can give the same error a line earlier.
                let known = |issue: &Value| {
                    let at = issue["range"]["start"]["line"].as_u64().unwrap_or(0) as usize;
                    issue["severity"] == 1 && (at..=at + 2).contains(&line)
                };
                if state.broken && message.contains(" (edition ") && state.base.iter().any(known) {
                    continue;
                }
                issues.push(issue(&doc.source, format!("line {line}: {message}"), 1));
            }
            if state.published != issues {
                state.published.clone_from(&issues);
                let update = diagnostics(&uri, doc.version, issues);
                if changed == Some(&uri)
                    && let Some(event) = events.iter_mut().find(|e| e["params"]["uri"] == uri)
                {
                    *event = update;
                } else {
                    events.push(update);
                }
            }
        }
    }

    /// Every site in the package that names the public definition `symbol`
    /// of the module at `uri`, by file. With `new`, also check that renaming
    /// them all to `new` is safe: no importer gains a conflicting name and
    /// the renamed package resolves every reference to the renamed target.
    /// Returns None when the symbol is not a public definition of a module.
    pub(super) fn package_sites(
        &self,
        uri: &str,
        symbol: &Symbol,
        new: Option<&str>,
    ) -> Option<Result<Vec<Sites>, String>> {
        if symbol.kind != Kind::Definition || !symbol.public {
            return None;
        }
        self.docs.get(uri)?.module.as_ref()?;
        let file = path(uri)?;
        Some(self.collect_sites(&file, uri, symbol, new))
    }

    fn collect_sites(
        &self,
        file: &Path,
        uri: &str,
        symbol: &Symbol,
        new: Option<&str>,
    ) -> Result<Vec<Sites>, String> {
        let project = self.package(file)?;
        let old = symbol.name.as_str();
        let target = Target {
            module: file.to_owned(),
            definition: Some(old.to_owned()),
        };
        let span = |f: &Fragment| Span {
            line: f.line,
            start: f.start,
            end: f.end,
        };
        let open = |f: &Path| {
            self.docs
                .iter()
                .find(|(u, _)| path(u).as_deref() == Some(f))
        };
        let options = names::Options {
            public: true,
            follow: true,
        };
        let mut out = vec![];
        let doc = &self.docs[uri];
        if let Some(new) = new {
            let d = symbol.declaration;
            names::rename_with(&doc.source, doc.language, d.line, d.start, new, options)
                .map_err(|e| format!("{}: {e}", file.display()))?;
        }
        out.push(Sites {
            uri: uri.to_owned(),
            version: Some(doc.version),
            spans: symbol.occurrences(),
            source: doc.source.clone(),
        });
        let mut before = 0;
        for (f, resolved) in &project.files {
            let hits = resolved
                .references
                .values()
                .flatten()
                .filter(|r| r.target == target)
                .collect::<Vec<_>>();
            before += hits.len();
            if f == file || tessera::modules::std_source(f).is_some() {
                continue;
            }
            let (site_uri, version, source) = match open(f) {
                Some((u, d)) => (u.clone(), Some(d.version), d.source.clone()),
                None => (
                    file_uri(f),
                    None,
                    std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?,
                ),
            };
            let mut spans: Vec<Span> = vec![];
            let language = Language::of(resolved.module.edition);
            let local = names::symbols(&source, language);
            for import in &resolved.module.imports {
                let Selection::Names(items) = &import.selection else {
                    continue;
                };
                for item in items.iter().filter(|i| i.name.text == old) {
                    let bound = &item.alias.as_ref().unwrap_or(&item.name).text;
                    if resolved
                        .bindings
                        .get(bound)
                        .is_none_or(|b| b.target != target)
                    {
                        continue;
                    }
                    let at = span(&item.name);
                    if item.alias.is_some() {
                        spans.push(at);
                        continue;
                    }
                    // `use m (mean)`: the import and every local use.
                    if let Some(new) = new {
                        names::rename_with(&source, language, at.line, at.start, new, options)
                            .map_err(|e| format!("{}: {e}", f.display()))?;
                    }
                    match local.iter().find(|s| s.declaration == at) {
                        Some(s) => spans.extend(s.occurrences()),
                        None => spans.push(at),
                    }
                }
            }
            for r in hits {
                let site = span(&r.site);
                if let Some(head) = r.site.text.strip_suffix(old)
                    && head.ends_with('.')
                {
                    // `s.mean`: only the member.
                    spans.push(Span {
                        start: site.end - old.len(),
                        ..site
                    });
                } else if r.site.text == old && !spans.contains(&site) {
                    // A wildcard import binds the name without naming it.
                    if let Some(new) = new
                        && (resolved.bindings.contains_key(new)
                            || local.iter().any(|s| s.name == new))
                    {
                        return Err(format!("{}: '{new}' is already bound there", f.display()));
                    }
                    spans.push(site);
                }
            }
            if !spans.is_empty() {
                spans.sort();
                spans.dedup();
                out.push(Sites {
                    uri: site_uri,
                    version,
                    spans,
                    source,
                });
            }
        }
        if let Some(new) = new {
            // Re-resolve the renamed package from the edited text.
            let mut overlays = std::collections::BTreeMap::new();
            for (u, d) in &self.docs {
                if let Some(f) = path(u) {
                    overlays.insert(f, d.source.clone());
                }
            }
            for s in &out {
                let edited = apply(&s.source, &s.spans, new);
                overlays.insert(path(&s.uri).ok_or("bad uri")?, edited);
            }
            let renamed = Project::package_from_overlays(Workspace::discover(file)?, overlays)
                .map_err(|e| format!("renaming {old} to {new} breaks the package: {e}"))?;
            let target = Target {
                definition: Some(new.to_owned()),
                ..target
            };
            let after = renamed
                .files
                .values()
                .flat_map(|r| r.references.values().flatten())
                .filter(|r| r.target == target)
                .count();
            if after != before {
                return Err(format!(
                    "renaming {old} to {new} would change {} references to {after}; nothing renamed",
                    before
                ));
            }
        }
        Ok(out)
    }

    /// Public names of the module that `alias` names, or that the `use` on
    /// `line` imports, with their signatures. Only the file's imports are
    /// resolved, so a body that is still being typed does not get in the way.
    pub(super) fn exports(
        &self,
        uri: &str,
        source: &str,
        target: Export<'_>,
    ) -> Option<Vec<(String, String)>> {
        const PROBE: &str = "tesseraCompletionProbe";
        let file = path(uri)?;
        let workspace = Workspace::discover(&file).ok()?;
        let mut text = String::new();
        for (i, l) in source.lines().enumerate() {
            let words: Vec<&str> = l.split_whitespace().collect();
            let import = words.first() == Some(&"use")
                || words.first() == Some(&"pub") && words.get(1) == Some(&"use");
            if let Export::Import(line) = target
                && i == line
            {
                // `use stats.basic (me` → `use stats.basic as probe`.
                let head = l.split('(').next().unwrap_or(l).trim_end();
                text.push_str(&format!("{head} as {PROBE}"));
            } else if import && (!l.contains('(') || l.contains(')')) {
                text.push_str(l);
            }
            text.push('\n');
        }
        let mut overlays = std::collections::BTreeMap::new();
        for (u, doc) in &self.docs {
            if let Some(f) = path(u)
                && f != file
            {
                overlays.insert(f, doc.source.clone());
            }
        }
        overlays.insert(file.clone(), text);
        let project = Project::from_overlays(workspace, overlays).ok()?;
        let alias = match target {
            Export::Namespace(alias) => alias,
            Export::Import(_) => PROBE,
        };
        let binding = project.files.get(&file)?.bindings.get(alias)?;
        if binding.target.definition.is_some() {
            return None;
        }
        let module = project.files.get(&binding.target.module)?;
        Some(
            module
                .bindings
                .iter()
                .filter(|(_, b)| b.public)
                .map(|(name, b)| {
                    let signature = project
                        .definition(&b.target)
                        .map(|d| {
                            let s: Vec<&str> = d.signature.iter().map(|s| s.text.trim()).collect();
                            s.join(" ")
                        })
                        .unwrap_or_else(|| "module".into());
                    (name.clone(), signature)
                })
                .collect(),
        )
    }

    pub(super) fn import_at(
        &self,
        uri: &str,
        line: usize,
        col: usize,
        hover: bool,
    ) -> Option<Value> {
        self.docs.get(uri)?.module.as_ref()?;
        let file = path(uri)?;
        let project = self.project(&file).ok()?;
        let module = &project.files[&file];
        let hit = |s: &Fragment| s.line == line && (s.start..=s.end).contains(&col);
        let (name, target) = module
            .references
            .values()
            .flatten()
            .find(|r| hit(&r.site))
            .map(|r| (r.site.text.as_str(), &r.target))
            .or_else(|| {
                module
                    .bindings
                    .iter()
                    .find(|(_, b)| hit(&b.site))
                    .map(|(name, b)| (name.as_str(), &b.target))
            })
            .or_else(|| {
                module.module.imports.iter().find_map(|import| {
                    let Selection::Names(names) = &import.selection else {
                        return None;
                    };
                    let item = names.iter().find(|n| hit(&n.name))?;
                    let name = item.alias.as_ref().unwrap_or(&item.name).text.as_str();
                    Some((name, &module.bindings.get(name)?.target))
                })
            })?;
        if target.module == file && !hover {
            return None;
        }
        if hover {
            let item = project.interface_item(&file, name, true, false).ok()?;
            return Some(
                json!({"contents":{"kind":"plaintext","value":item.text_with_witnesses()}}),
            );
        }
        let link = project.interface_source(target)?;
        let open = self
            .docs
            .iter()
            .find(|(u, _)| path(u).as_ref() == Some(&target.module));
        let (dest, source) = if let Some((u, d)) = open {
            (u.clone(), d.source.clone())
        } else if let Some(file) = std_checkout_file(&target.module) {
            (file_uri(&file), std::fs::read_to_string(&file).ok()?)
        } else if let Some(source) = tessera::modules::std_source(&target.module) {
            (target.module.display().to_string(), source.to_owned())
        } else {
            (
                file_uri(&target.module),
                std::fs::read_to_string(&target.module).ok()?,
            )
        };
        if !link.matches(&source) {
            return None;
        }
        let s = link.declaration;
        Some(
            json!({"uri":dest,"range":range(&source,tessera::names::Span{line:s.line,start:s.start,end:s.end})}),
        )
    }
}
