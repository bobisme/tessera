//! File-backed modules share the CLI's offline resolver. A buffer shadows
//! disk contents only at its canonical path, including across re-exports.
use super::{Server, diagnostics, issue, range};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tessera::modules::{Fragment, Project, Selection, Workspace};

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
        let project = Project::from_overlays(workspace, overlays)?;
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
                }
                Ok(())
            });
            let doc = self.docs.get_mut(&uri).unwrap();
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
        if target.module == file {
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
                "{} {ty}\n{docs}\n{}",
                def.name.text,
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
