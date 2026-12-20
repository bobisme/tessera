use super::{Error, Result, Specification, Value, input, json, text};

pub(super) fn verdict(spec: Specification) -> Value {
    match spec {
        Specification::Report => json!({"status":"report"}),
        Specification::Complete(reason) => json!({"status":"complete","reason":reason}),
        Specification::NoOutput { input, reason } => {
            json!({"status":"noOutput","input":input,"reason":reason})
        }
        Specification::Ambiguous {
            input,
            first,
            second,
        } => json!({"status":"ambiguous","input":input,"first":first,"second":second}),
        Specification::Inconclusive { tested } => {
            json!({"status":"inconclusive","tested":tested})
        }
    }
}

// Pure request: no revision, worker state or implicit acceptance of a choice.
pub(super) fn request(p: &Value) -> Result<Value> {
    if p.get("revision").is_some() {
        return Err(Error::params(
            "refine requires a standalone spec, without a revision",
        ));
    }
    let header = &super::spec_header(text(p, "spec")?)?;
    let mut examples = vec![];
    if let Some(items) = p.get("examples") {
        let items = items
            .as_array()
            .filter(|a| a.len() <= 64)
            .ok_or_else(|| Error::params("expected at most 64 examples"))?;
        for item in items {
            let xs = input(&item["input"])?;
            let ys = input(&item["output"])?;
            if xs.len() > 1024 || ys.len() > 1024 {
                return Err(Error::params("example vectors are limited to 1024 entries"));
            }
            examples.push((xs, ys));
        }
    }
    let r = tessera::refinement::refine(header, &examples)?;
    let status = match r.original {
        Specification::Complete(_) => "complete",
        Specification::NoOutput { .. } => "noOutput",
        _ if r.question.is_some() => "question",
        _ if r.alternatives.len() == 1 => "candidate",
        _ if r.generated > 0 && r.alternatives.is_empty() => "noMatch",
        _ => "inconclusive",
    };
    let options=r.alternatives.into_iter().map(|a|{
        json!({"additions":a.additions,"spec":a.spec,"text":a.program.source,
            "reason":a.program.reason,"selectionEligible":a.program.graph.selection_request().is_ok(),
            "quantileEligible":a.program.graph.is_quantile() && a.program.graph.contract_request().is_ok()})
    }).collect::<Vec<_>>();
    let question = r.question.map(|q| {
        let answers = q
            .answers
            .into_iter()
            .map(|(output, options)| json!({"output":output,"options":options}))
            .collect::<Vec<_>>();
        json!({"input":q.input,"answers":answers})
    });
    Ok(
        json!({"status":status,"original":verdict(r.original),"generated":r.generated,
        "tested":r.tested,"options":options,"question":question}),
    )
}
