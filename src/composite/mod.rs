//! Mixed programs share the pipeline graph but cannot enter the selection verifier.
use super::*;
use std::fmt::Write;
mod fusion;
mod native;
mod prefix;
mod queries;
mod schedule;
use queries::Cache;
pub use queries::{Live, Workload};
use schedule::{Moments, Route, Schedule};

pub struct Program {
    graph: Graph,
    schedule: Schedule,
}

impl Program {
    pub fn parse(source: &str) -> Result<Self, String> {
        let graph = parser::lower(source, true)?;
        let schedule = Schedule::new(&graph);
        Ok(Self { graph, schedule })
    }
    pub fn reference(&self, xs: &[i64]) -> Result<String, String> {
        self.graph
            .execute(xs.to_vec(), false)
            .map(|slots| self.render(&slots))
    }
    pub fn inspect(&self, xs: &[i64]) -> Result<String, String> {
        self.graph.run(xs.to_vec(), true)
    }
    fn render(&self, slots: &[Value]) -> String {
        let fields = self
            .graph
            .outputs
            .iter()
            .map(|(name, id)| format!("{name}: {}", slots[*id]))
            .collect::<Vec<_>>();
        format!("⟨{}⟩", fields.join(", "))
    }
    pub fn run(&self, xs: &[i64]) -> Result<String, String> {
        self.evaluate(xs, None)
    }
    pub fn explain(&self) -> String {
        let mut text = self.schedule.explain(&self.graph);
        if self.fused().is_some() {
            text.push_str(
                "\nNative: fused positive moments and top-k; scalar or AVX-512, checked fallback.",
            );
        }
        text
    }
    fn evaluate(&self, xs: &[i64], cache: Option<&Cache>) -> Result<String, String> {
        if let Some(saved) = cache
            && let Some(answer) = saved.only(self)
        {
            return Ok(answer);
        }
        let mut slots = vec![Value::Vector(xs.to_vec())];
        let mut local = HashMap::new();
        for (i, node) in self.graph.nodes.iter().enumerate() {
            let src = node.source;
            let x = &slots[src];
            let fast = match (&self.schedule.routes[i], x) {
                (Route::Skip, _) => Some(Value::Vector(vec![])),
                (Route::Rank { input, k, desc }, _) => {
                    let Value::Vector(v) = &slots[*input] else {
                        unreachable!()
                    };
                    cache
                        .and_then(|c| c.top(*input, *k, *desc))
                        .or_else(|| prefix::prefix(v, *k, *desc))
                        .map(Value::Vector)
                }
                (Route::Summary, Value::Vector(v)) => {
                    let group = &self.schedule.groups[&src];
                    let saved = cache.and_then(|c| c.stats.get(&src));
                    if saved.is_none() && !group.worthwhile(v.len()) {
                        None
                    } else {
                        let stats = saved.unwrap_or_else(|| {
                            local
                                .entry(src)
                                .or_insert_with(|| Moments::new(v, group.power))
                        });
                        stats.read(&node.op).map(Value::Int)
                    }
                }
                _ => None,
            };
            let result = if let Some(value) = fast {
                Ok(value)
            } else {
                match &node.op {
                    Op::Binary(op, r) => op
                        .apply(x, &slots[*r], node.ty)
                        .map_err(|e| format!("{op:?} %{} %{r}: {e}", src)),
                    Op::Take(k) if matches!(self.schedule.routes[i], Route::Rank { .. }) => {
                        let Route::Rank { input, .. } = self.schedule.routes[i] else {
                            unreachable!()
                        };
                        Op::Take(*k).apply(&slots[input])
                    }
                    op => op.apply(x),
                }
            };
            let value = result.map_err(|e| format!("line {}: {e} (from %{src})", node.line))?;
            slots.push(value)
        }
        Ok(self.render(&slots))
    }
}
