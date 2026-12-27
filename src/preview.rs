//! Reuse successful values in the checked integer graph's existing schedule.
use crate::{Computation, ExecutionFailure, Graph, Node, Op, Value, verification::Claim};
use std::{mem::size_of, sync::Arc};

pub const RETAINED_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct Cache {
    previous: Option<Snapshot>,
}

struct Snapshot {
    values: Vec<Value>,
    keys: Vec<Key>,
}

struct Key {
    computation: Arc<Computation>,
    choice: Option<Claim>,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reuse {
    pub reused_nodes: usize,
    pub invalidated_nodes: usize,
    pub retained_bytes: usize,
}

impl Cache {
    pub fn run<T>(
        &mut self,
        graph: &Graph,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> (Result<Vec<(String, T)>, ExecutionFailure>, Reuse) {
        let previous = self.previous.take();
        let mut stats = Reuse {
            invalidated_nodes: previous.as_ref().map_or(0, |old| old.keys.len()),
            ..Reuse::default()
        };
        if !graph.nodes.iter().all(cacheable) {
            let result = graph.run_with_failure(input, false, encode);
            return (result.map(|out| out.fields), stats);
        }
        if let Err(failure) = graph.admit_checked(&input) {
            return (Err(failure), stats);
        }

        let choices = graph.prefix_choices();
        let previous = previous
            .filter(|old| matches!(&old.values[0], Value::Vector(prior) if prior == &input));
        let mut values = Vec::with_capacity(graph.nodes.len() + 1);
        // Move cached values rather than copying their array payloads.
        let mut old = previous.map(|previous| {
            let mut values = previous.values.into_iter();
            values.next();
            previous.keys.into_iter().zip(values)
        });
        let mut same = Vec::with_capacity(graph.nodes.len() + 1);
        same.push(old.is_some());
        values.push(Value::Vector(input));
        for (node, &choice) in graph.nodes.iter().zip(&choices) {
            let cached = old.as_mut().and_then(Iterator::next).filter(|(key, _)| {
                key.choice == choice
                    && key.computation == node.computation
                    && same[node.source]
                    && !matches!(node.op, Op::Binary(_, rhs) if !same[rhs])
            });
            same.push(cached.is_some());
            let value = if let Some((_, value)) = cached {
                stats.reused_nodes += 1;
                stats.invalidated_nodes -= 1;
                value
            } else {
                match graph.execute_choice(node, &values, choice, node.optimized_work().is_some()) {
                    Ok(value) => value,
                    Err(failure) => return (Err(failure), stats),
                }
            };
            values.push(value);
        }
        for clause in graph
            .contracts
            .iter()
            .filter(|clause| clause.output.is_some())
        {
            if let Err(failure) = graph.check_postcondition(clause, &values) {
                return (Err(failure), stats);
            }
        }
        let fields = graph.encode_fields(&values, encode);
        // Count retained heap capacities, including the slot and key tables
        // and the inline computations owned through Arc. Excludes allocator
        // headers, temporary allocations, the graph and encoded replies.
        let bytes = values.capacity() * size_of::<Value>()
            + graph.nodes.len()
                * (size_of::<Key>() + size_of::<Computation>() + 2 * size_of::<usize>())
            + values.iter().map(payload_bytes).sum::<usize>();
        if bytes <= RETAINED_LIMIT {
            self.previous = Some(Snapshot {
                values,
                keys: graph
                    .nodes
                    .iter()
                    .zip(choices)
                    .map(|(node, choice)| Key {
                        computation: Arc::clone(&node.computation),
                        choice,
                    })
                    .collect(),
            });
            stats.retained_bytes = bytes;
        }
        (Ok(fields), stats)
    }
}

fn cacheable(node: &Node) -> bool {
    matches!(
        node.op,
        Op::Abs
            | Op::Sign
            | Op::Frequencies
            | Op::KeysByCount { .. }
            | Op::Take(_)
            | Op::SelectRank(_)
            | Op::Product
            | Op::Sum
            | Op::Length
            | Op::Reverse
            | Op::ToF64
            | Op::Positive
            | Op::Sort
            | Op::Binary(..)
    )
}

fn payload_bytes(value: &Value) -> usize {
    match value {
        Value::Vector(xs) => xs.capacity() * size_of::<i64>(),
        Value::Counts(xs) => xs.capacity() * size_of::<(i64, usize)>(),
        Value::Reals(xs) => xs.capacity() * size_of::<f64>(),
        Value::Int(_) | Value::Real(_) | Value::Bool(_) => 0,
        Value::Large(value) => value.payload(),
        Value::Tuple(_) | Value::Record(_) => unreachable!("cacheable operations produce leaves"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_payload_does_not_survive_preview() {
        let graph = crate::parse("f(x) ← x → reverse → length").unwrap();
        let mut cache = Cache::default();
        let input = vec![1; RETAINED_LIMIT / size_of::<i64>()];
        for _ in 0..2 {
            let (result, stats) = cache.run(&graph, input.clone(), Clone::clone);
            assert_eq!(result.unwrap()[0].1, Value::Int(input.len() as i64));
            assert_eq!(stats.retained_bytes, 0);
            assert_eq!(stats.reused_nodes, 0);
        }
    }

    #[test]
    fn binary_right_operand_edit_invalidates_the_consumer() {
        let mut cache = Cache::default();
        let input = vec![3, 2, 1];
        let first = crate::parse("f(x) ← sum(x) - length(x)").unwrap();
        let second = crate::parse("f(x) ← sum(x) - product(x)").unwrap();
        let (result, _) = cache.run(&first, input.clone(), Clone::clone);
        assert_eq!(result.unwrap()[0].1, Value::Int(3));
        let (result, stats) = cache.run(&second, input, Clone::clone);
        assert_eq!(result.unwrap()[0].1, Value::Int(0));
        assert_eq!(stats.reused_nodes, 1);
        assert_eq!(stats.invalidated_nodes, 2);
    }
}
