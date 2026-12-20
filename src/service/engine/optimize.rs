use super::{Engine, Error, Graph, Result, Safety, Value, input, json, number, text};
use std::{
    hint::black_box,
    time::{Duration, Instant},
};
use tessera::verification::search::Cost;

fn cost(c: Cost, ns: Option<u64>) -> Value {
    json!({"fullRankings":c.ranks.full,"boundedEntries":c.ranks.bounded_entries,
        "nodes":c.nodes,"medianNs":ns})
}

pub(super) fn parameter(p: &Value, key: &str, default: u64, max: u64) -> Result<u64> {
    let n = if p.get(key).is_some() {
        number(p, key)?
    } else {
        default
    };
    if n > max {
        return Err(Error::params(&format!("{key} must be at most {max}")));
    }
    Ok(n)
}

// Rotate the start of each round. Include execution and runtime contracts;
// copying the supplied input and serializing results are outside the timer.
fn measure(graphs: &[&Graph], xs: &[i64], deadline: Instant) -> Result<Option<Vec<u64>>> {
    let mut times = vec![[0u64; 9]; graphs.len()];
    for round in 0..=9 {
        for j in 0..graphs.len() {
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let i = (round + j) % graphs.len();
            let input = xs.to_vec();
            let start = Instant::now();
            black_box(graphs[i].run_with(input, false, |v| {
                black_box(v);
            })?);
            if round > 0 {
                times[i][round - 1] = start.elapsed().as_nanos() as u64;
            }
        }
    }
    Ok(Some(
        times
            .into_iter()
            .map(|mut t| {
                t.sort_unstable();
                t[4]
            })
            .collect(),
    ))
}

impl Engine {
    pub(super) fn optimize(&mut self, p: &Value) -> Result<Value> {
        let start = Instant::now();
        let id = number(p, "revision")?;
        if p.get("preserve").is_some() && p["preserve"] != "equivalent" {
            return Err(Error::params("optimization requires preserve: equivalent"));
        }
        let objective = p
            .get("objective")
            .map(|_| text(p, "objective"))
            .transpose()?
            .unwrap_or("workspace");
        let sample = match objective {
            "workspace" if p.get("input").is_none() => None,
            "workspace" => return Err(Error::params("input is only used for runtime")),
            "runtime" => Some(input(&p["input"])?),
            _ => return Err(Error::params("expected workspace or runtime objective")),
        };
        let limit = parameter(p, "maxCandidates", 8, 32)? as usize;
        let deadline = start + Duration::from_millis(parameter(p, "budgetMs", 5000, 60000)?);
        self.get(id)?;
        let original = self.revisions[&id].graph()?;
        let before = original.search_cost();
        let mut report = json!({"revision":id,"status":"unchanged","objective":objective,
            "before":cost(before,None),"generated":0,"proofAttempts":0,"trials":[]});
        if limit == 0 || start == deadline {
            report["reason"] = json!("budget");
            return Ok(report);
        }
        let proposals = match original.proposals(limit) {
            Ok(v) => v,
            Err(reason) => {
                report["status"] = json!("inconclusive");
                report["reason"] = json!(reason);
                return Ok(report);
            }
        };
        report["generated"] = json!(proposals.len());
        if proposals.is_empty() {
            report["reason"] = json!("noAlternatives");
            return Ok(report);
        }
        let timings = if let Some(xs) = sample {
            let graphs = std::iter::once(original)
                .chain(proposals.iter().map(|q| &q.graph))
                .collect::<Vec<_>>();
            let Some(t) = measure(&graphs, &xs, deadline)? else {
                report["reason"] = json!("budget");
                return Ok(report);
            };
            report["before"] = cost(before, Some(t[0]));
            Some(t)
        } else {
            None
        };
        let mut trials = vec![];
        let mut better = vec![];
        for (i, q) in proposals.iter().enumerate() {
            let c = q.graph.search_cost();
            let ns = timings.as_ref().map(|t| t[i + 1]);
            let improves = match &timings {
                Some(t) => t[i + 1] * 100 < t[0] * 95,
                None => c < before,
            };
            trials.push(
                json!({"cost":cost(c,ns),"mergedNodes":q.merged,"projections":q.projections,
                "status":if improves{"pending"}else{"notCheaper"}}),
            );
            if improves {
                better.push((ns, c, i));
            }
        }
        better.sort_unstable();
        let mut attempts = 0;
        let mut reason = if better.is_empty() {
            "noImprovement"
        } else {
            "unproved"
        };
        for (_, _, i) in better {
            if Instant::now() >= deadline {
                reason = "budget";
                break;
            }
            let q = &proposals[i];
            let graph = &q.graph;
            let analysis = graph.analyze();
            let contracted = original.has_contracts() || self.revisions[&id].contract_checked;
            if analysis.safety == Safety::Impossible
                || analysis.unresolved != 0
                || (contracted && graph.contract_request().is_err())
            {
                trials[i]["status"] = json!("unsupportedGuarantees");
                continue;
            }
            let Ok(body) = graph.pair_request(original) else {
                trials[i]["status"] = json!("unsupportedPair");
                continue;
            };
            attempts += 1;
            let Some(deps) = self
                .kernel
                .certify_pair(&body)
                .map_err(|e| Error::new(-32010, e.to_string()))?
            else {
                trials[i]["status"] = json!("inconclusive");
                continue;
            };
            // Only publish after both equivalence and the normal standalone
            // certificate pass. No speculative state can move the head.
            let winner = proposals.into_iter().nth(i).unwrap();
            let scope = if contracted {
                original.contract_scope()
            } else {
                "graph"
            };
            let child = self.insert(Some(id), winner.source, winner.graph, Some(scope))?;
            report["equivalence"] = Self::pair_evidence(child, id, &deps, false);
            self.revisions.get_mut(&child).unwrap().equivalent_to = Some((id, deps));
            trials[i]["status"] = json!("selected");
            report["status"] = json!("improved");
            report["revision"] = json!(child);
            report["head"] = self.describe(child)?["head"].clone();
            report["against"] = json!(id);
            report["text"] = json!(self.get(child)?.source);
            report["after"] = trials[i]["cost"].clone();
            report["certificateScope"] = json!(scope);
            break;
        }
        if report["status"] != "improved" {
            report["reason"] = json!(reason);
            if reason == "unproved" {
                report["status"] = json!("inconclusive");
            }
        }
        for trial in &mut trials {
            if trial["status"] == "pending" {
                trial["status"] = json!("notChecked");
            }
        }
        report["proofAttempts"] = json!(attempts);
        report["trials"] = Value::Array(trials);
        Ok(report)
    }
}
