//! One process-local workflow. Checkpoints contain decisions and private
//! drafts. No revision is visible until the final turn succeeds.
use super::{Engine, Error, Result, Value, input, json, number, optimize::parameter, text};
use std::time::{Duration, Instant};
use tessera::{Library, Specification, refinement};

#[derive(Clone)]
enum Phase {
    Refine,
    Answer(Vec<i64>),
    Approve,
    Synthesize,
    Certify,
    Optimize(String), // exact contract request accepted by the private kernel
}

#[derive(Clone)]
pub(super) struct Job {
    turn: u64,
    original: String,
    fields: Vec<(String, String)>,
    field: usize,
    examples: Vec<(Vec<i64>, Vec<i64>)>,
    additions: Vec<String>,
    phase: Phase,
    draft: String,
    options: Value,
    export: bool,
}

fn keys(p: &Value, allowed: &[&str]) -> Result<()> {
    let Some(obj) = p.as_object() else {
        return Err(Error::params("expected named parameters"));
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) && !matches!(key.as_str(), "budgetMs" | "maxSteps") {
            return Err(Error::params(&format!(
                "unexpected programming parameter: {key}"
            )));
        }
    }
    Ok(())
}

impl Job {
    fn new(p: &Value) -> Result<Self> {
        keys(
            p,
            &["spec", "objective", "input", "maxCandidates", "export"],
        )?;
        let original = text(p, "spec")?;
        if original.len() > 16384 {
            return Err(Error::params("spec exceeds 16 KiB"));
        }
        let original = super::spec_header(original)?;
        let original = original.as_str();
        let objective = p
            .get("objective")
            .map(|_| text(p, "objective"))
            .transpose()?
            .unwrap_or("workspace");
        let mut options =
            json!({"objective":objective,"maxCandidates":parameter(p,"maxCandidates",8,32)?});
        match objective {
            "workspace" if p.get("input").is_none() => {}
            "runtime" => {
                let xs = input(&p["input"])?;
                if xs.len() > 65536 {
                    return Err(Error::params("runtime sample exceeds 65536 integers"));
                }
                options["input"] = json!(xs);
            }
            _ => {
                return Err(Error::params(
                    "use workspace without input or runtime with input",
                ));
            }
        }
        let export = p
            .get("export")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| Error::params("expected boolean export"))
            })
            .transpose()?
            .unwrap_or(false);
        let report = tessera::report_header(original);
        Ok(Self {
            turn: 0,
            original: original.into(),
            fields: if report {
                vec![]
            } else {
                refinement::fields(original)?
            },
            field: 0,
            examples: vec![],
            additions: vec![],
            phase: if report {
                Phase::Synthesize
            } else {
                Phase::Refine
            },
            draft: String::new(),
            options,
            export,
        })
    }

    fn spec(&self) -> String {
        if self.additions.is_empty() {
            self.original.clone()
        } else {
            format!(
                "{}\n{}",
                self.original.trim_end(),
                self.additions.join("\n")
            )
        }
    }

    fn resume(&mut self, p: &Value) -> Result<()> {
        let action = text(p, "action")?;
        match (&self.phase, action) {
            (Phase::Answer(xs), "answer") => {
                keys(p, &["job", "turn", "action", "output"])?;
                let ys = input(&p["output"])?;
                if ys.len() > 1024 {
                    return Err(Error::params("answer exceeds 1024 integers"));
                }
                refinement::validate_example(&self.fields[self.field].1, xs, &ys)?;
                self.examples.push((xs.clone(), ys));
                self.phase = Phase::Refine;
            }
            (Phase::Approve, "approve") => {
                keys(p, &["job", "turn", "action"])?;
                self.phase = Phase::Synthesize;
            }
            (
                Phase::Refine | Phase::Synthesize | Phase::Certify | Phase::Optimize(_),
                "continue",
            ) => {
                keys(p, &["job", "turn", "action"])?;
            }
            _ => return Err(Error::params("action does not match the pending decision")),
        }
        Ok(())
    }

    fn refine_field(&mut self) -> Result<Option<Value>> {
        let (name, spec) = &self.fields[self.field];
        let r = refinement::refine(spec, &self.examples)?;
        if let Some(q) = r.question {
            let answers = q
                .answers
                .into_iter()
                .map(|(output, ids)| json!({"output":output,"remaining":ids.len()}))
                .collect::<Vec<_>>();
            let response =
                json!({"status":"question","field":name,"input":q.input,"answers":answers});
            self.phase = Phase::Answer(q.input);
            return Ok(Some(response));
        }
        if !matches!(r.original, Specification::Complete(_)) {
            if r.alternatives.len() != 1 {
                let reason = match r.original {
                    Specification::NoOutput { .. } => "noOutput",
                    _ if r.generated > 0 && r.alternatives.is_empty() => "noMatch",
                    _ => "inconclusive",
                };
                return Ok(Some(
                    json!({"status":"blocked","field":name,"reason":reason,
                    "original":super::refine::verdict(r.original)}),
                ));
            }
            for line in &r.alternatives[0].additions {
                if name == "result" {
                    self.additions.push(line.clone());
                    continue;
                }
                let predicate = line
                    .strip_prefix("ensures result ")
                    .ok_or_else(|| Error::params("invalid refinement"))?;
                self.additions.push(format!("ensures {name} {predicate}"));
            }
        }
        self.examples.clear();
        self.field += 1;
        if self.field == self.fields.len() {
            if !self.additions.is_empty() {
                self.phase = Phase::Approve;
                return Ok(Some(
                    json!({"status":"approval","additions":self.additions,"spec":self.spec()}),
                ));
            }
            self.phase = Phase::Synthesize;
        }
        Ok(None)
    }

    fn stage(&self) -> &'static str {
        match self.phase {
            Phase::Refine | Phase::Answer(_) => "refine",
            Phase::Approve => "approval",
            Phase::Synthesize => "synthesize",
            Phase::Certify => "certify",
            Phase::Optimize(_) => "optimize",
        }
    }
}

impl Engine {
    pub(super) fn program(&mut self, p: &Value) -> Result<Value> {
        let deadline =
            Instant::now() + Duration::from_millis(parameter(p, "budgetMs", 5000, 60000)?);
        let steps = parameter(p, "maxSteps", 64, 128)?;
        if steps == 0 {
            return Err(Error::params("maxSteps must be positive"));
        }
        let (id, mut job) = if p.get("job").is_some() {
            let id = number(p, "job")?;
            let current = self
                .jobs
                .get(&id)
                .ok_or_else(|| Error::new(-32020, "unknown or finished job".into()))?;
            if number(p, "turn")? != current.turn {
                return Err(Error::new(-32021, "stale programming turn".into()));
            }
            if p["action"] == "cancel" {
                keys(p, &["job", "turn", "action"])?;
                self.jobs.remove(&id);
                return Ok(json!({"status":"cancelled","job":id}));
            }
            // Commit the updated checkpoint only after a successful request.
            let mut job = current.clone();
            job.resume(p)?;
            (id, job)
        } else {
            if self.jobs.len() >= 32 {
                return Err(Error::new(
                    -32004,
                    "cancel or finish an existing job".into(),
                ));
            }
            let job = Job::new(p)?;
            let id = self.next_job;
            self.next_job += 1;
            (id, job)
        };
        let mut spent = 0;
        let mut response = loop {
            if spent >= steps || Instant::now() >= deadline {
                break json!({"status":"paused","next":job.stage()});
            }
            spent += 1;
            match job.phase {
                Phase::Refine => {
                    if let Some(event) = job.refine_field()? {
                        break event;
                    }
                }
                Phase::Synthesize => {
                    let spec = job.spec();
                    let program = if job.fields.len() > 1 {
                        Library::default().local(&spec)
                    } else {
                        tessera::synthesize(&spec)
                    }?;
                    if let Err(reason) = program.graph.contract_request() {
                        break json!({"status":"blocked","reason":"unsupportedCertification","message":reason,"spec":spec});
                    }
                    job.draft = program.source;
                    job.phase = Phase::Certify;
                }
                Phase::Certify => {
                    let graph = tessera::parse(&job.draft)?;
                    if let Some(xs) = job.options.get("input") {
                        graph
                            .run_with_failure(input(xs)?, false, |_| ())
                            .map_err(|failure| Error::execution(-32000, failure))?;
                    }
                    self.kernel
                        .verify_contract(&graph)
                        .map_err(|e| Error::new(-32010, e))?;
                    job.phase = Phase::Optimize(graph.contract_request()?);
                }
                Phase::Optimize(ref checked) => {
                    break self.finish_program(&job, checked, deadline)?;
                }
                Phase::Answer(_) | Phase::Approve => {
                    unreachable!("pending decisions require a matching action")
                }
            }
        };
        response["job"] = json!(id);
        response["steps"] = json!(spent);
        if matches!(
            response["status"].as_str(),
            Some("paused" | "approval" | "question")
        ) {
            job.turn += 1;
            response["turn"] = json!(job.turn);
            self.jobs.insert(id, job);
        } else {
            self.jobs.remove(&id);
        }
        Ok(response)
    }

    fn finish_program(&mut self, job: &Job, checked: &str, deadline: Instant) -> Result<Value> {
        // The immutable private draft was certified in the preceding stage.
        // All revisions created here belong to a new, isolated family.
        let graph = tessera::parse(&job.draft)?;
        if graph.contract_request()? != checked {
            return Err(Error::new(
                -32010,
                "draft no longer matches checked theorem".into(),
            ));
        }
        let base = self.insert(None, job.draft.clone(), graph, None)?;
        let r = self.revisions.get_mut(&base).unwrap();
        r.graph_checked = true;
        r.contract_checked = true;
        let result = (|| {
            let mut params = job.options.clone();
            params["revision"] = json!(base);
            params["budgetMs"] = json!(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64
            );
            let mut search = self.optimize(&params)?;
            let id = number(&search, "revision")?;
            // The intermediate pre-promotion head is private to this call.
            search.as_object_mut().unwrap().remove("head");
            search.as_object_mut().unwrap().remove("text");
            let winner = self.get(id)?;
            let graph = winner.graph()?;
            let mut response = json!({"status":"done","spec":job.spec(),"additions":job.additions,
                "revision":id,"head":id,"baseline":base,"text":winner.source,
                "evidence":{"scope":graph.contract_scope(),"checker":"Lean 4.36.0","model":"list"},
                "optimization":search});
            if job.export {
                response["certificate"] = json!(format!(
                    "import StableTop\n{}",
                    graph.checked_certificate()?
                ));
                if id != base {
                    response["equivalenceCertificate"] =
                        json!(graph.pair_certificate(self.get(base)?.graph()?)?);
                }
            }
            if id != base {
                self.call(
                    "tessera/promote",
                    &json!({"revision":id,"expectedHead":base,"preserve":"equivalent"}),
                )?;
            }
            Ok(response)
        })();
        if result.is_err() {
            self.close(base)?;
        }
        result
    }
}
