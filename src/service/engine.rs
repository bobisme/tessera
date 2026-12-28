use super::{Error, Result, edits, number, text};
use crate::worker::LeanBackend;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tessera::{
    ExecutionFailure, FailureClass, Graph, Library, Safety, Specification, language::Language,
    verification::Session,
};

/// A source in a request has no package.
const ALONE: Language = Language::Today;

mod optimize;
mod program;
mod refine;

fn spec_header(source: &str) -> Result<String> {
    if !tessera::modules::has_interface(source, ALONE) {
        return Ok(source.into());
    }
    let module = tessera::modules::parse("request.tes", source)?;
    let def = module.select_spec(None, true)?;
    if !def.signature.is_empty() {
        return Err(Error::params(
            "typed synthesis requires the CLI for result validation",
        ));
    }
    Ok(def.header()?)
}

fn input(value: &Value) -> Result<Vec<i64>> {
    serde_json::from_value(value.clone()).map_err(|_| Error::params("expected i64 input array"))
}

/// The client sent text, not a file, so drop the placeholder file name.
fn authored(mut failure: ExecutionFailure) -> ExecutionFailure {
    let spans = [&mut failure.declaration, &mut failure.call];
    for span in spans.into_iter().flatten() {
        span.file = None;
    }
    for span in &mut failure.related {
        span.file = None;
    }
    failure.message = failure.message.replace("restricted.tes:", "");
    failure
}

fn claims(graph: &Graph) -> BTreeSet<tessera::verification::Claim> {
    graph
        .obligations()
        .into_iter()
        .map(|site| site.claim)
        .chain(graph.contract_sites().into_iter().map(|site| site.claim))
        .collect()
}

pub(super) struct Revision {
    pub source: String,
    body: Body,
    root: u64,
    pub(super) parent: Option<u64>,
    shared: usize,
    graph_checked: bool,
    contract_checked: bool,
    // Only the last exact comparison is retained. IDs are never recycled.
    equivalent_to: Option<(u64, Vec<String>)>,
}

enum Body {
    Graph(Box<Graph>),
    Array(
        Box<tessera::composite::Program>,
        Option<Box<tessera::modules::Linked>>,
    ),
}

impl Revision {
    pub(super) fn graph(&self) -> Result<&Graph> {
        match &self.body {
            Body::Graph(graph) => Ok(graph),
            Body::Array(..) => Err(Error::params("method requires a list-model graph revision")),
        }
    }

    fn verify(&mut self, backend: &mut LeanBackend, scope: &str) -> Result<Value> {
        let graph = self.graph()?;
        let reused = match scope {
            s if s == graph.contract_scope() => self.contract_checked,
            "graph" => self.graph_checked,
            _ => {
                return Err(Error::params(
                    "expected graph or matching selection/report/quantile scope",
                ));
            }
        };
        if !reused {
            let verdict = if scope != "graph" {
                backend.verify_contract(graph)
            } else {
                backend
                    .certify_graph(graph)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            };
            verdict.map_err(|message| Error::new(-32010, message))?;
            self.graph_checked = true;
            self.contract_checked = scope != "graph";
        }
        Ok(json!({"scope":scope,"checker":"Lean 4.36.0","model":"list","reused":reused}))
    }
}

pub(super) struct Engine {
    jobs: BTreeMap<u64, program::Job>,
    next_job: u64,
    next: u64,
    revisions: BTreeMap<u64, Revision>,
    heads: BTreeMap<u64, u64>,
    // One lazy, private kernel for concrete certificates. The ordinary
    // operation checker retains its separate receipt and invalidation rules.
    kernel: LeanBackend,
    claims: Session<LeanBackend>,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            jobs: BTreeMap::new(),
            next_job: 1,
            next: 1,
            revisions: BTreeMap::new(),
            heads: BTreeMap::new(),
            kernel: LeanBackend::default(),
            claims: Session::new(LeanBackend::persistent(false)),
        }
    }
}

impl Engine {
    pub fn get(&self, id: u64) -> Result<&Revision> {
        self.revisions
            .get(&id)
            .ok_or_else(|| Error::new(-32001, format!("unknown revision {id}")))
    }

    pub fn same_family(&self, a: u64, b: u64) -> Result<bool> {
        Ok(self.get(a)?.root == self.get(b)?.root)
    }

    pub fn describe(&self, id: u64) -> Result<Value> {
        let r = self.get(id)?;
        if matches!(r.body, Body::Array(..)) {
            return Ok(
                json!({"revision":id,"parent":r.parent,"head":self.heads[&r.root],
                "sharedNodes":0,"graphCertified":false,"selectionCertified":false,
                "quantileCertified":false,"reportCertified":false,"executionModel":"tensor",
                "prefixRewrites":0}),
            );
        }
        let graph = r.graph()?;
        Ok(
            json!({"revision":id,"parent":r.parent,"head":self.heads[&r.root],
            "sharedNodes":r.shared,"graphCertified":r.graph_checked,"selectionCertified":r.contract_checked && graph.contract_scope()=="selection",
            "quantileCertified":r.contract_checked && graph.is_quantile(),
            "reportCertified":r.contract_checked && graph.is_report(),
            "signature":graph.signature().trim(),"prefixRewrites":graph.obligations().len()}),
        )
    }

    fn insert(
        &mut self,
        parent: Option<u64>,
        source: String,
        graph: Graph,
        scope: Option<&str>,
    ) -> Result<u64> {
        self.insert_body(parent, source, Body::Graph(Box::new(graph)), scope)
    }

    fn insert_body(
        &mut self,
        parent: Option<u64>,
        source: String,
        mut body: Body,
        scope: Option<&str>,
    ) -> Result<u64> {
        const MAX_REVISIONS: usize = 1024;
        if self.revisions.len() >= MAX_REVISIONS {
            return Err(Error::execution(
                -32004,
                ExecutionFailure::new(
                    FailureClass::ResourceLimit,
                    "open_revision",
                    "revision limit reached; release unused revisions",
                )
                .with_counts("revisions", self.revisions.len() + 1, MAX_REVISIONS),
            ));
        }
        let id = self.next;
        let (root, shared) = if let Some(p) = parent {
            let old = self.get(p)?;
            let shared = match (&mut body, &old.body) {
                (Body::Graph(graph), Body::Graph(previous)) => graph.share_unchanged(previous),
                _ => 0,
            };
            (old.root, shared)
        } else {
            (id, 0)
        };
        let mut r = Revision {
            source,
            body,
            root,
            parent,
            shared,
            graph_checked: false,
            contract_checked: false,
            equivalent_to: None,
        };
        // Atomically publish: a failed request cannot create a revision.
        if let Some(scope) = scope {
            r.verify(&mut self.kernel, scope)?;
        }
        self.next += 1;
        self.heads.entry(root).or_insert(id);
        self.revisions.insert(id, r);
        Ok(id)
    }

    pub fn parse(
        &mut self,
        parent: Option<u64>,
        source: String,
        scope: Option<&str>,
    ) -> Result<u64> {
        let linked = if tessera::modules::has_interface(&source, ALONE) {
            let project = tessera::modules::Project::from_restricted_source(source.clone())?;
            Some(Box::new(project.link()?))
        } else {
            None
        };
        let code = linked.as_ref().map_or(&source, |linked| &linked.source);
        if let Some(array) = tessera::composite::Program::parse_array(code)? {
            return self.insert_body(parent, source, Body::Array(Box::new(array), linked), scope);
        }
        self.parse_graph(parent, source, scope)
    }

    pub(super) fn parse_graph(
        &mut self,
        parent: Option<u64>,
        source: String,
        scope: Option<&str>,
    ) -> Result<u64> {
        let graph = tessera::parse(&source)?;
        self.insert(parent, source, graph, scope)
    }

    pub fn close(&mut self, id: u64) -> Result<()> {
        let root = self.get(id)?.root;
        self.heads.remove(&root);
        self.revisions.retain(|_, r| r.root != root);
        Ok(())
    }

    pub fn forget(&mut self, id: u64) -> Result<()> {
        let root = self.get(id)?.root;
        if self.heads[&root] == id {
            return Err(Error::params("cannot release the current head"));
        }
        self.revisions.remove(&id);
        Ok(())
    }

    fn equivalent(&mut self, id: u64, against: u64, export: bool) -> Result<Value> {
        let reference = self.get(against)?.graph()?;
        let candidate = self.get(id)?;
        let unknown = |reason: String| json!({"revision":id,"against":against,"status":"inconclusive","reason":reason});
        let cached = candidate
            .equivalent_to
            .as_ref()
            .filter(|(old, _)| *old == against);
        let reused = cached.is_some();
        let deps = if let Some((_, deps)) = cached {
            deps.clone()
        } else {
            let body = match candidate.graph()?.pair_request(reference) {
                Ok(body) => body,
                Err(reason) => return Ok(unknown(reason)),
            };
            let Some(deps) = self
                .kernel
                .certify_pair(&body)
                .map_err(|e| Error::new(-32010, e.to_string()))?
            else {
                return Ok(unknown("symbolic equivalence was not established".into()));
            };
            self.revisions.get_mut(&id).unwrap().equivalent_to = Some((against, deps.clone()));
            deps
        };
        let mut result = Self::pair_evidence(id, against, &deps, reused);
        if export {
            result["certificate"] = json!(
                self.get(id)?
                    .graph()?
                    .pair_certificate(self.get(against)?.graph()?)?
            );
        }
        Ok(result)
    }

    fn pair_evidence(id: u64, against: u64, deps: &[String], reused: bool) -> Value {
        json!({"revision":id,"against":against,"status":"equivalent","reused":reused,
            "checker":"Lean 4.36.0","model":"list","axioms":deps,"contracts":"matched",
            "observations":["successOrFailure","orderedFields"]})
    }

    pub fn call(&mut self, method: &str, p: &Value) -> Result<Value> {
        let scope = p.get("certify").map(|_| text(p, "certify")).transpose()?;
        if scope.is_some()
            && !matches!(
                method,
                "tessera/open" | "tessera/edit" | "tessera/synthesize"
            )
        {
            return Err(Error::params("certify applies to open, edit or synthesize"));
        }
        match method {
            "tessera/primitives" => {
                let name = p.get("name").map(|_| text(p, "name")).transpose()?;
                return tessera::catalogue::query(name).map_err(|e| Error::params(&e));
            }
            "tessera/program" => return self.program(p),
            "tessera/optimize" => return self.optimize(p),
            "tessera/spec" => {
                return Ok(refine::verdict(tessera::specification(&spec_header(
                    text(p, "spec")?,
                )?)?));
            }
            "tessera/determine" => {
                if p.get("revision").is_some() {
                    return Err(Error::params("provide standalone .tes source as spec"));
                }
                let source = text(p, "spec")?;
                let selection = text(p, "selection")?;
                let only = p.get("only").map(|_| text(p, "only")).transpose()?;
                let module = tessera::modules::parse("request.tes", source)?;
                let def = module.select_spec(only, false)?;
                return super::determination(def, selection, p, || {
                    tessera::modules::Project::from_stdin(source.into())
                });
            }
            "tessera/refine" => return refine::request(p),
            "tessera/open" => {
                let id = self.parse(None, text(p, "text")?.into(), scope)?;
                return self.describe(id);
            }
            "tessera/synthesize" => {
                let parent = p
                    .get("revision")
                    .map(|_| number(p, "revision"))
                    .transpose()?;
                if let Some(id) = parent {
                    self.get(id)?;
                }
                let spec = &spec_header(text(p, "spec")?)?;
                let library = Library::default();
                let program = match p
                    .get("strategy")
                    .map(|_| text(p, "strategy"))
                    .transpose()?
                    .unwrap_or("joint")
                {
                    "joint" => library.synthesize(spec),
                    "local" => library.local(spec),
                    "enumerate" => library.enumerate(spec),
                    _ => return Err(Error::params("unknown synthesis strategy")),
                }?;
                let id = self.insert(parent, program.source, program.graph, scope)?;
                let mut result = self.describe(id)?;
                result["text"] = json!(self.get(id)?.source);
                result["candidates"] = json!(program.candidates);
                return Ok(result);
            }
            "tessera/edit" => {
                let id = number(p, "revision")?;
                let old = self.get(id)?;
                let source = match (p.get("text"), p.get("changes")) {
                    (Some(Value::String(s)), None) => s.clone(),
                    (None, Some(changes)) => edits::apply(&old.source, changes)?,
                    _ => return Err(Error::params("provide either text or changes")),
                };
                let child = self.parse(Some(id), source, scope)?;
                return self.describe(child);
            }
            "tessera/inspectGraph"
            | "tessera/run"
            | "tessera/certify"
            | "tessera/check"
            | "tessera/promote"
            | "tessera/comparePlans"
            | "tessera/equivalent"
            | "tessera/explainInvalidation"
            | "tessera/findCounterexample"
            | "tessera/suggest"
            | "tessera/release"
            | "tessera/close" => {}
            _ => return Err(Error::method(method)),
        }
        let id = number(p, "revision")?;
        let r = self.get(id)?;
        match method {
            "tessera/run" => {
                if p.get("target").is_some() {
                    let target = text(p, "target")?;
                    if target != "cpu" {
                        return Err(Error::execution(
                            -32000,
                            ExecutionFailure::unsupported_target(
                                "run",
                                target,
                                format!("unsupported service execution target: {target}"),
                            ),
                        ));
                    }
                }
                let inspect = match p.get("inspect") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    _ => return Err(Error::params("expected boolean inspect")),
                };
                if let Body::Array(array, linked) = &r.body {
                    let dims = p
                        .get("dims")
                        .map(|_| text(p, "dims"))
                        .transpose()?
                        .unwrap_or("");
                    let mut run =
                        array
                            .run_array_json(&p["input"], dims, inspect)
                            .map_err(|failure| {
                                let failure = match linked {
                                    Some(linked) => authored(linked.execution_failure(failure)),
                                    None => failure,
                                };
                                Error::execution(-32000, failure)
                            })?;
                    run["revision"] = json!(id);
                    return Ok(run);
                }
                let xs = input(&p["input"])?;
                let out = r
                    .graph()?
                    .run_with_failure(xs, inspect, tessera::value_json)
                    .map_err(|failure| Error::execution(-32000, failure))?;
                let fields: Vec<_> = (out.fields.into_iter())
                    .map(|(name, value)| Ok((name, value?)))
                    .collect::<std::result::Result<_, String>>()
                    .map_err(|error| Error::new(-32000, error))?;
                let trace = out
                    .trace
                    .iter()
                    .map(|t| json!({"expression":t.expression,"type":t.ty,"value":t.value}))
                    .collect::<Vec<_>>();
                return Ok(json!({"revision":id,"fields":fields,"trace":trace}));
            }
            "tessera/release" => {
                self.forget(id)?;
                return Ok(Value::Null);
            }
            "tessera/close" => {
                self.close(id)?;
                return Ok(Value::Null);
            }
            _ => {}
        }
        let graph = r.graph()?;
        match method {
            "tessera/inspectGraph" => {
                let mut info = self.describe(id)?;
                let a = graph.analyze();
                info["text"] = json!(r.source);
                info["analysis"] = json!({"safety":format!("{:?}",a.safety),"guards":a.guards,
                    "contracts":a.contracts,"guarantees":a.guarantees,"unresolved":a.unresolved});
                let request: Value =
                    serde_json::from_str(&graph.graph_request()).expect("graph encoding");
                info["outputs"] = request[0].clone();
                info["reference"] = request[1].clone();
                info["optimized"] = request[2].clone();
                info["plan"] = json!(graph.plan(false));
                info["primitivePlan"] = graph.primitive_plan();
                Ok(info)
            }
            "tessera/suggest" => {
                let s = graph.suggest()?;
                Ok(
                    json!({"declared":s.declared,"promises":s.promises,"requirements":s.requirements,"remaining":s.remaining}),
                )
            }
            "tessera/certify" => {
                let scope = text(p, "scope")?;
                let mut evidence = self
                    .revisions
                    .get_mut(&id)
                    .unwrap()
                    .verify(&mut self.kernel, scope)?;
                evidence["revision"] = json!(id);
                Ok(evidence)
            }
            "tessera/check" => {
                let a = graph.analyze();
                let report = self
                    .claims
                    .check(self.revisions[&id].graph()?)
                    .map_err(|e| Error::new(-32010, e))?;
                Ok(
                    json!({"revision":id,"checkSequence":report.revision,"checked":report.checked,
                    "safety":format!("{:?}",a.safety),"unresolved":a.unresolved,"guards":a.guards,
                    "retained":report.retained,"restored":report.restored,"disk":report.cached,
                    "inactive":report.inactive.len(),"changedNodes":report.changed,
                    "rules":report.receipts.iter().map(|r|r.evidence.rule).collect::<Vec<_>>()}),
                )
            }
            "tessera/findCounterexample" => {
                use tessera::FailureSearch::*;
                let outcome = graph.search_failure();
                let message = outcome.to_string();
                let result = match outcome {
                    Witness { input, failure } => json!({
                        "found":true,"input":input,"failure":failure,"bounded":true,"message":message
                    }),
                    NoFailure { .. } => json!({"found":false,"bounded":true,"message":message}),
                    NoAdmittedInputs => json!({"found":null,"bounded":true,"message":message}),
                };
                Ok(result)
            }
            "tessera/explainInvalidation" => {
                let old = self.get(number(p, "against")?)?.graph()?;
                let before = claims(old);
                let after = claims(graph);
                Ok(json!({"revision":id,
                    "removed":before.difference(&after).map(ToString::to_string).collect::<Vec<_>>(),
                    "added":after.difference(&before).map(ToString::to_string).collect::<Vec<_>>(),
                    "retained":before.intersection(&after).map(ToString::to_string).collect::<Vec<_>>(),
                    "contractReview":graph.preserve(old).err(),
                    "graphCertified":r.graph_checked,"selectionCertified":r.contract_checked && graph.contract_scope()=="selection",
                    "quantileCertified":r.contract_checked && graph.is_quantile(),
                    "reportCertified":r.contract_checked && graph.is_report()}))
            }
            "tessera/equivalent" => {
                let export = match p.get("export") {
                    Some(Value::Bool(b)) => *b,
                    None => false,
                    _ => return Err(Error::params("expected boolean export")),
                };
                self.equivalent(id, number(p, "against")?, export)
            }
            "tessera/comparePlans" => {
                let old = self.get(number(p, "against")?)?.graph()?;
                let cost = |g: &Graph| {
                    let c = g.rank_cost();
                    json!({"fullRankings":c.full,"boundedEntries":c.bounded_entries,"rewrites":g.obligations().len()})
                };
                let sample = p.get("input").map(input).transpose()?;
                use tessera::ComparisonFailure::*;
                let result = graph.compare_checked(old, sample.as_deref());
                let status = match &result {
                    Ok(_) => "agree",
                    Err(Different(_)) => "different",
                    Err(Inconclusive(_)) => "inconclusive",
                    Err(Review(_)) => "review",
                };
                Ok(
                    json!({"bounded":true,"status":status,"passed":result.is_ok(),"message":result.unwrap_or_else(|e|e.to_string()),
                    "candidate":cost(graph),"reference":cost(old)}),
                )
            }
            "tessera/promote" => {
                let head = self.heads[&r.root];
                if head != number(p, "expectedHead")? {
                    return Err(Error::new(
                        -32003,
                        format!("stale head; current revision {head}"),
                    ));
                }
                let old = self.get(head)?;
                graph.preserve(old.graph()?)?;
                let analysis = graph.analyze();
                if !r.graph_checked
                    || ((old.contract_checked || !analysis.contracts.is_empty())
                        && !r.contract_checked)
                    || analysis.safety == Safety::Impossible
                    || analysis.unresolved != 0
                {
                    return Err(Error::new(
                        -32010,
                        "promotion requires certification covering the candidate's guarantees"
                            .into(),
                    ));
                }
                let root = r.root;
                let proof = match p.get("preserve") {
                    None => None,
                    Some(v) if v == "equivalent" => {
                        let evidence = self.equivalent(id, head, false)?;
                        if evidence["status"] != "equivalent" {
                            return Err(Error::new(
                                -32010,
                                format!("equivalence required: {}", evidence["reason"]),
                            ));
                        }
                        Some(evidence)
                    }
                    _ => return Err(Error::params("expected preserve: equivalent")),
                };
                self.heads.insert(root, id);
                let mut result = self.describe(id)?;
                if let Some(proof) = proof {
                    result["equivalence"] = proof;
                }
                Ok(result)
            }
            _ => unreachable!(),
        }
    }
}
