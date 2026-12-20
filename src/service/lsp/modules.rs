//! File-backed modules share the CLI's offline resolver. A buffer shadows
//! disk contents only at its canonical path, including across re-exports.
use super::{Server, diagnostics, issue, range};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tessera::modules::{Fragment, Project, Selection, Target, Workspace};
use tessera::names::{self, Kind, Span, Symbol};

pub(super) struct State {
    base: Vec<Value>,
    published: Vec<Value>,
    dependencies: Option<BTreeSet<PathBuf>>,
}
impl State {
    pub(super) fn new(base: Vec<Value>) -> Self {
        Self {
            published: base.clone(),
            base,
            dependencies: None,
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
    PathBuf::from(String::from_utf8(bytes).ok()?)
        .canonicalize()
        .ok()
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

fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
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
            let result = self.project(&entry).and_then(|project| {
                deps = Some(project.files.keys().cloned().collect());
                for def in &project.files[&entry].module.definitions {
                    if def.is_hole() {
                        continue;
                    }
                    let linked = project.link_definition(&entry, def)?;
                    if !tessera::report_header(&linked.source)
                        && tessera::composite::Program::uses_extensions(&linked.source)
                    {
                        tessera::composite::Program::parse(&linked.source)
                            .map_err(|e| linked.diagnostic(e))?;
                    } else {
                        tessera::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
                    }
                    // Checks in this file's own lines, not in imported helpers.
                    for (line, what) in
                        tessera::types::failure_sites(&linked.source).unwrap_or_default()
                    {
                        if let Some((file, original)) = linked.origin(line)
                            && file == entry
                            && let Some(at) = original.checked_sub(1)
                            && !sites.contains(&(at, what.clone()))
                        {
                            sites.push((at, what));
                        }
                    }
                }
                Ok(())
            });
            let doc = self.docs.get_mut(&uri).unwrap();
            doc.failures = if result.is_ok() { sites } else { vec![] };
            let state = doc.module.as_mut().unwrap();
            state.dependencies = deps;
            let mut issues = state.base.clone();
            if let Err(message) = result {
                let location = message
                    .strip_prefix(&format!("{}:", entry.display()))
                    .unwrap_or("");
                let line = location
                    .trim_start_matches("line ")
                    .split(':')
                    .next()
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(1);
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
            names::rename_with(&doc.source, d.line, d.start, new, options)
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
            let local = names::symbols(&source);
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
                        names::rename_with(&source, at.line, at.start, new, options)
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
        let target = module
            .references
            .values()
            .flatten()
            .find(|r| hit(&r.site))
            .map(|r| &r.target)
            .or_else(|| {
                module
                    .bindings
                    .values()
                    .find(|b| hit(&b.site))
                    .map(|b| &b.target)
            })
            .or_else(|| {
                module.module.imports.iter().find_map(|import| {
                    let Selection::Names(names) = &import.selection else {
                        return None;
                    };
                    let item = names.iter().find(|n| hit(&n.name))?;
                    Some(
                        &module
                            .bindings
                            .get(&item.alias.as_ref().unwrap_or(&item.name).text)?
                            .target,
                    )
                })
            })?;
        if target.module == file && !hover {
            return None;
        }
        let def = project.definition(target)?;
        if hover {
            let docs = def
                .docs
                .iter()
                .map(|d| d.text.trim_start_matches('#').trim())
                .collect::<Vec<_>>()
                .join("\n");
            let signature = def
                .signature
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let embedded = tessera::modules::std_source(&target.module).is_some();
            let ty = if signature.is_empty() && !embedded {
                project
                    .link_definition(&target.module, def)
                    .ok()
                    .and_then(|l| super::types(&l.source))
                    .unwrap_or_default()
            } else {
                signature
            };
            let body = format!(
                "{} {ty}\n{docs}\n{}\n{}",
                def.name.text,
                project.effects(target)?,
                target.module.display()
            );
            return Some(json!({"contents":{"kind":"plaintext","value":body}}));
        }
        let open = self
            .docs
            .iter()
            .find(|(u, _)| path(u).as_ref() == Some(&target.module));
        let (dest, source) = if let Some(source) = tessera::modules::std_source(&target.module) {
            (target.module.display().to_string(), source.to_owned())
        } else if let Some((u, d)) = open {
            (u.clone(), d.source.clone())
        } else {
            (
                file_uri(&target.module),
                std::fs::read_to_string(&target.module).ok()?,
            )
        };
        let s = &def.name;
        let text = source.lines().nth(s.line)?;
        if text.get(s.start..s.end) != Some(&s.text) {
            return None;
        }
        Some(
            json!({"uri":dest,"range":range(&source,tessera::names::Span{line:s.line,start:s.start,end:s.end})}),
        )
    }
}
