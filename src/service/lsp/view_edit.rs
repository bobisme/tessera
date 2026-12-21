use super::{Error, Result, Server, number, text};
use serde_json::{Value, json};
use tessera::authoring::{self, Edit, View};

mod delta;

#[derive(PartialEq, Eq)]
enum Snapshot {
    Revision(u64),
    Document { uri: String, version: i64 },
}

#[derive(Default)]
pub(super) struct Review {
    sequence: u64,
    pending: Option<(Snapshot, Edit)>,
    cache: Option<delta::Cached>,
}

impl Review {
    pub(super) fn close(&mut self, closing: &str) {
        if self.cache.as_ref().is_some_and(|c| c.for_document(closing)) {
            self.cache = None;
        }
        if matches!(&self.pending, Some((Snapshot::Document { uri, .. }, _)) if uri == closing) {
            self.pending = None;
        }
    }
}

impl Server {
    fn view_snapshot(&self, p: &Value, required_version: bool) -> Result<Snapshot> {
        if p.get("certify").is_some() {
            return Err(Error::params("view requests do not certify revisions"));
        }
        if p.get("uri").is_none() {
            return Ok(Snapshot::Revision(number(p, "revision")?));
        }
        if p.get("revision").is_some() {
            return Err(Error::params("use uri or revision"));
        }
        let uri = text(p, "uri")?;
        let doc = self.document(uri)?;
        let version = match p.get("version") {
            None if !required_version => doc.version,
            Some(version) if version.is_i64() => version.as_i64().unwrap(),
            _ => return Err(Error::params("expected integer document version")),
        };
        if !doc.synced || version != doc.version {
            return Err(Error::new(
                -32801,
                "document changed or is out of sync".into(),
            ));
        }
        Ok(Snapshot::Document {
            uri: uri.into(),
            version,
        })
    }

    fn view_source(&self, target: &Snapshot) -> Result<&str> {
        match target {
            Snapshot::Revision(id) => Ok(&self.engine.get(*id)?.source),
            Snapshot::Document { uri, .. } => Ok(&self.document(uri)?.source),
        }
    }

    pub(super) fn authoring_view(&self, p: &Value) -> Result<Value> {
        let view = match p.get("view").map(|_| text(p, "view")).transpose()? {
            None | Some("graph") => View::Graph,
            Some("pipeline") => View::Pipeline,
            Some("glyph") => View::Glyph,
            _ => return Err(Error::params("expected graph, pipeline or glyph view")),
        };
        let target = self.view_snapshot(p, false)?;
        let result = authoring::render(self.view_source(&target)?, view);
        match target {
            Snapshot::Revision(id) => {
                let mut result = result?;
                result["revision"] = json!(id);
                Ok(result)
            }
            Snapshot::Document { uri, version } => {
                let mut result = result.map_err(|why| Error::new(-32001, why))?;
                result["document"] = json!({"uri":uri,"version":version});
                let doc = self.document(&uri)?;
                result["revision"] = json!(doc.last.filter(|_| doc.valid));
                Ok(result)
            }
        }
    }

    pub(super) fn review_view_edit(&mut self, method: &str, p: &Value) -> Result<Value> {
        let target = self.view_snapshot(p, true)?;
        if matches!(&target, Snapshot::Document { uri, .. } if uri.starts_with("tessera-std:")) {
            return Err(Error::params("embedded source is read-only"));
        }
        let source = self.view_source(&target)?;
        if method == "tessera/prepareViewEdit" {
            let snapshot = text(p, "snapshot")?;
            if authoring::snapshot_id(source) != snapshot {
                return Err(Error::new(
                    -32003,
                    "stale view snapshot; reopen the view".into(),
                ));
            }
            let operation = usize::try_from(number(p, "operation")?)
                .map_err(|_| Error::params("operation ID out of range"))?;
            let operand = serde_json::from_value(p["value"].clone())
                .map_err(|_| Error::params("expected a nonnegative take count or asc/desc"))?;
            let inputs = p
                .get("inputs")
                .map(|value| {
                    serde_json::from_value::<Vec<Vec<i64>>>(value.clone())
                        .map_err(|_| Error::params("expected an array of integer input arrays"))
                })
                .transpose()?
                .unwrap_or_default();
            let selection = p
                .get("selection")
                .map(|_| text(p, "selection"))
                .transpose()?
                .unwrap_or("result");
            let edit =
                authoring::prepare_edit(source, snapshot, operation, operand, &inputs, selection)?;
            if edit.text.len() > super::super::MAX_FRAME {
                return Err(Error::params("document too large"));
            }
            let mut result = edit.report.clone();
            self.view_edit.sequence += 1;
            result["review"] = json!(self.view_edit.sequence);
            result["snapshot"] = json!(snapshot);
            self.view_edit.pending = Some((target, edit));
            return Ok(result);
        }

        let review = number(p, "review")?;
        let Some((base, edit)) = self
            .view_edit
            .pending
            .as_ref()
            .filter(|_| review == self.view_edit.sequence)
        else {
            return Err(Error::new(
                -32003,
                "unknown or expired view edit review".into(),
            ));
        };
        if base != &target {
            return Err(Error::new(
                -32003,
                "view edit review is for a different snapshot".into(),
            ));
        }
        let result = match target {
            Snapshot::Revision(id) => {
                let child = self.engine.parse(Some(id), edit.text.clone(), None)?;
                self.engine.describe(child)?
            }
            Snapshot::Document { uri, version } => {
                let position = |at: usize| {
                    let prefix = &source[..at];
                    let line = prefix.bytes().filter(|&byte| byte == b'\n').count();
                    let character = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
                    json!({"line":line,"character":character})
                };
                json!({"edit":{"documentChanges":[{"textDocument":{"uri":uri,"version":version},
                    "edits":[{"range":{"start":position(edit.range.start),"end":position(edit.range.end)},
                        "newText":edit.replacement}]}]}})
            }
        };
        self.view_edit.pending = None;
        Ok(result)
    }
}
