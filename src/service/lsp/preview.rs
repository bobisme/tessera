use super::{Error, Result, Server, modules, text};
use serde_json::{Value, json};
use std::{path::Path, time::Instant};
use tessera::{
    Graph,
    language::Language,
    modules::{Linked, Project, Workspace, has_main},
    preview::{Cache, RETAINED_LIMIT, Reuse},
};

#[derive(Default)]
pub(super) struct State {
    entry: Option<(String, Cache)>,
}

impl State {
    pub(super) fn clear(&mut self, uri: &str) {
        if self.entry.as_ref().is_some_and(|(entry, _)| entry == uri) {
            self.entry = None;
        }
    }

    fn for_entry(&mut self, uri: &str) -> &mut Cache {
        if self.entry.as_ref().is_none_or(|(entry, _)| entry != uri) {
            self.entry = Some((uri.into(), Cache::default()));
        }
        &mut self.entry.as_mut().unwrap().1
    }
}

impl Server {
    fn preview_graph(
        &self,
        uri: &str,
        source: &str,
        language: Language,
    ) -> Result<(Graph, Linked, String)> {
        let mut snapshot = blake3::Hasher::new();
        snapshot.update(b"tessera.editor-preview/1\0");
        let path = modules::path(uri);
        let owned = path.as_deref().map(Workspace::owns_file).transpose()?;
        let linked = if super::module_syntax(source)
            || tessera::modules::has_interface(source, language)
            || has_main(source)
            || owned == Some(true)
        {
            let project = match path {
                Some(entry) => self.project(&entry)?,
                None => Project::from_stdin(source.into())?,
            };
            let entry = &project.workspace.entry;
            let definition = project
                .entry_definition(None)
                .ok_or_else(|| Error::params("no executable entry definition"))?;
            let effects = &project.files[entry].effects[&definition.name.text];
            if !effects.inferred.is_empty() || effects.unresolved_callback {
                return Err(Error::params("preview requires a pure integer graph"));
            }
            snapshot.update(project.source_snapshot().as_bytes());
            // The portable source snapshot can match after moving a package.
            // Preview failures refer to actual paths in this editor session.
            for path in project.files.keys() {
                let bytes = path.as_os_str().as_encoded_bytes();
                snapshot.update(&(bytes.len() as u64).to_le_bytes());
                snapshot.update(bytes);
            }
            project
                .link_entry_with_failure(None, false)
                .map_err(|failure| Error::execution(-32000, failure))?
        } else {
            snapshot.update(blake3::hash(source.as_bytes()).as_bytes());
            Linked::standalone(
                path.as_deref().unwrap_or_else(|| Path::new(uri)),
                source.into(),
            )
        };
        if !tessera::report_header(&linked.source)
            && tessera::composite::Program::uses_extensions(&linked.source)
        {
            return Err(Error::params("preview requires a pure integer graph"));
        }
        let graph = tessera::parse(&linked.source).map_err(|why| linked.diagnostic(why))?;
        Ok((graph, linked, snapshot.finalize().to_hex().to_string()))
    }

    pub(super) fn preview(&mut self, p: &Value) -> Result<Value> {
        let setup = Instant::now();
        let uri = text(p, "uri")?;
        if p.get("revision").is_some()
            || p.get("certify").is_some()
            || uri.starts_with("tessera-std:")
        {
            return Err(Error::params(
                "preview requires an editable document URI and version",
            ));
        }
        let version = p["version"]
            .as_i64()
            .ok_or_else(|| Error::params("expected integer document version"))?;
        let doc = self.document(uri)?;
        if !doc.synced || doc.version != version {
            return Err(Error::new(
                -32801,
                "document changed or is out of sync".into(),
            ));
        }
        let incremental = match p.get("mode").map(|_| text(p, "mode")).transpose()? {
            None | Some("incremental") => true,
            Some("full") => false,
            _ => return Err(Error::params("expected incremental or full mode")),
        };
        let expected = p.get("snapshot").map(|_| text(p, "snapshot")).transpose()?;
        let input = serde_json::from_value(p["input"].clone())
            .map_err(|_| Error::params("expected i64 input array"))?;
        let (graph, linked, snapshot) = match self.preview_graph(uri, &doc.source, doc.language) {
            Ok(prepared) => prepared,
            Err(error) => {
                if incremental {
                    self.preview.clear(uri);
                }
                return Err(error);
            }
        };
        if expected.is_some_and(|expected| expected != snapshot) {
            return Err(Error::new(-32801, "preview source snapshot changed".into()));
        }
        let setup_ns = setup.elapsed().as_nanos();
        let run = Instant::now();
        let encode = tessera::value_json;
        let (outcome, reuse) = if incremental {
            self.preview.for_entry(uri).run(&graph, input, encode)
        } else {
            (
                graph
                    .run_with_failure(input, false, encode)
                    .map(|out| out.fields),
                Reuse::default(),
            )
        };
        let run_ns = run.elapsed().as_nanos();
        let outcome = match outcome {
            Ok(fields) => {
                let fields: Vec<_> = (fields.into_iter())
                    .map(|(name, value)| Ok((name, value?)))
                    .collect::<std::result::Result<_, String>>()
                    .map_err(|error| Error::new(-32000, error))?;
                json!({"fields": fields})
            }
            Err(failure) => json!({"failure": linked.execution_failure(failure)}),
        };
        Ok(json!({
            "document": {"uri": uri, "version": version},
            "snapshot": snapshot,
            "mode": if incremental { "incremental" } else { "full" },
            "outcome": outcome,
            "reuse": reuse,
            "retainedLimitBytes": RETAINED_LIMIT,
            "timing": {"setupNs": setup_ns, "runNs": run_ns},
        }))
    }
}
