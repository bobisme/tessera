use super::{Error, Result, Server, Snapshot, number, text};
use serde_json::{Value, json};

// One retained full result per connection. The handle covers the entire
// result (including the view and revision), not just the source digest.
const LIMIT: usize = super::super::super::MAX_FRAME;
const MAX_CHANGES: usize = 4096;

pub(super) struct Cached {
    target: Snapshot,
    handle: String,
    full: Value,
}

impl Cached {
    pub(super) fn for_document(&self, closing: &str) -> bool {
        matches!(&self.target, Snapshot::Document { uri, .. } if uri == closing)
    }
}

// Replace-only JSON Patch keeps paths independent. A changed key set or
// length replaces its enclosing container, so no index ever shifts.
fn changes(old: &Value, new: &Value, path: &str, out: &mut Vec<Value>) -> bool {
    if old == new {
        return true;
    }
    match (old, new) {
        (Value::Object(a), Value::Object(b))
            if a.len() == b.len() && b.keys().all(|key| a.contains_key(key)) =>
        {
            b.iter().all(|(key, value)| {
                let part = key.replace('~', "~0").replace('/', "~1");
                changes(&a[key], value, &format!("{path}/{part}"), out)
            })
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .all(|(index, (x, y))| changes(x, y, &format!("{path}/{index}"), out)),
        _ if out.len() >= MAX_CHANGES => false,
        _ => {
            out.push(json!({"op":"replace", "path":path, "value":new}));
            true
        }
    }
}

fn encoded(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("JSON values serialize")
}

fn bounded(reply: Value, budget: usize) -> Result<Value> {
    let size = encoded(&reply).len();
    if size > budget {
        return Err(Error::params(&format!(
            "view result needs {size} bytes; raise budget (maximum {LIMIT})"
        )));
    }
    Ok(reply)
}

impl Server {
    pub(in crate::service::lsp) fn view_delta(&mut self, p: &Value) -> Result<Value> {
        let fields = p
            .as_object()
            .ok_or_else(|| Error::params("expected viewDelta params object"))?;
        if fields.keys().any(|key| {
            !matches!(
                key.as_str(),
                "revision" | "uri" | "version" | "view" | "base" | "budget"
            )
        }) || fields.contains_key("uri") != fields.contains_key("version")
            || fields.contains_key("uri") == fields.contains_key("revision")
        {
            return Err(Error::params(
                "expected revision or uri with version; optional view, base and budget",
            ));
        }
        let budget = if fields.contains_key("budget") {
            let bytes = number(p, "budget")?;
            if !(1..=LIMIT as u64).contains(&bytes) {
                return Err(Error::params(&format!(
                    "expected budget between 1 and {LIMIT} bytes"
                )));
            }
            bytes as usize
        } else {
            LIMIT
        };
        let target = self.view_snapshot(p, true)?;
        let base = if fields.contains_key("base") {
            let handle = text(p, "base")?;
            let stale = || {
                Error::new(
                    -32003,
                    "stale view base; omit base for a full refresh".into(),
                )
            };
            let cached = self
                .view_edit
                .cache
                .as_ref()
                .filter(|c| c.handle == handle)
                .ok_or_else(stale)?;
            match (&cached.target, &target) {
                (Snapshot::Document { uri: old, .. }, Snapshot::Document { uri, .. })
                    if old == uri => {}
                (Snapshot::Revision(old), Snapshot::Revision(id)) => {
                    self.engine.get(*old).map_err(|_| stale())?;
                    let revision = self.engine.get(*id)?;
                    if old != id && revision.parent != Some(*old) {
                        return Err(stale());
                    }
                }
                _ => return Err(stale()),
            }
            let view = if fields.contains_key("view") {
                text(p, "view")?
            } else {
                "graph"
            };
            if cached.target == target && cached.full["view"] == view {
                return bounded(json!({"base":handle, "handle":handle, "patch":[]}), budget);
            }
            Some(cached)
        } else {
            None
        };
        let full = self.authoring_view(p)?;
        let bytes = encoded(&full);
        if bytes.len() > LIMIT {
            return Err(Error::params(
                "view exceeds cache limit; select a smaller program",
            ));
        }
        let handle = blake3::hash(&bytes).to_hex().to_string();
        let patch = base.and_then(|cached| {
            let mut ops = vec![];
            changes(&cached.full, &full, "", &mut ops)
                .then(|| json!({"base":cached.handle, "handle":handle, "patch":ops}))
        });
        let reply = match patch {
            Some(patch) if encoded(&patch).len() < bytes.len() => patch,
            _ => json!({"handle":handle, "full":full}),
        };
        // A failed refresh must leave the client's previous base usable.
        let reply = bounded(reply, budget)?;
        self.view_edit.cache = Some(Cached {
            target,
            handle,
            full,
        });
        Ok(reply)
    }
}
