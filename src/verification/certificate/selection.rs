//! Derive the reference trace from the typed DAG, and the theorem's goals
//! separately from the declared input and output clauses. Lean links the two.
use super::super::Predicate;
use super::{Graph, Op};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Copy)]
enum Stage {
    Pool(bool), // positive filter applied
    Table,
    Ranked,
    Taken(usize, usize), // original source and cap, for a projected take
    Presented,
}

impl Graph {
    // Normalize away slots, names and quotas. The link instantiates k with
    // the current quota, supplies the bound and checks the concrete trace.
    fn selection_branch(&self, src: usize) -> Result<(String, String), String> {
        let mut xs = "xs".to_owned();
        let mut pool = "xs".to_owned();
        let mut law = "Flow.start xs".to_owned();
        let mut descending = false;
        let mut frequency = false;
        for op in self.branch(src) {
            match op {
                Op::Positive => {
                    xs = format!("({xs}.filter positive)");
                    pool = "(xs.filter positive)".into();
                    law = format!("Flow.filter ({law})");
                }
                Op::Sort => {
                    xs = format!("({xs}.mergeSort ascending)");
                    descending = false;
                    law = format!("Flow.sort ({law})");
                }
                Op::Reverse => {
                    xs = format!("({xs}.reverse)");
                    descending = !descending;
                    law = format!("Flow.reverse ({law})");
                }
                Op::Frequencies => {
                    xs = "(frequencyRows xs)".into();
                    law = "Flow.frequencies xs".into();
                }
                Op::KeysByCount { descending: d } => {
                    frequency = true;
                    descending = d;
                    xs = format!("(({xs}.mergeSort (rank {d})).map Prod.fst)");
                    law = format!("Flow.rankKeys {d} ({law})");
                }
                _ => return Err("unsupported branch before selection".into()),
            }
        }
        let (base, goal, rule) = if frequency {
            (
                "(firstKeys xs)",
                format!("({xs}.take k).length = k ∧ FrequencyResult {descending} xs ({xs}.take k)"),
                "Graph.keys",
            )
        } else {
            (
                pool.as_str(),
                format!("Flow.Pick {pool} ({xs}.take k) k {descending} {descending}"),
                "Flow.take",
            )
        };
        let body = format!(
            "(xs : List Int) (k : Nat) (h : k ≤ {base}.length) :\n    strict k {xs} = some ({xs}.take k) ∧\n    {goal} :=\n  {rule} ({law}) h\n"
        );
        let name = format!("tesseraBranch{}", blake3::hash(body.as_bytes()));
        Ok((name, body))
    }

    fn goal(&self, name: &str, slot: usize, index: usize) -> Result<String, String> {
        use Predicate::*;
        let clauses = self
            .contracts
            .iter()
            .filter(|c| c.output.as_deref() == Some(name))
            .map(|c| c.predicate)
            .collect::<Vec<_>>();
        let unsupported =
            || format!("field {name}: need a supported selection contract and input bound");
        self.field_site(name, slot).ok_or_else(unsupported)?;
        let k = clauses
            .iter()
            .find_map(|p| if let Length(k) = p { Some(k) } else { None })
            .ok_or_else(unsupported)?;
        if let Some(&most) = clauses
            .iter()
            .find_map(|p| if let Frequent(d) = p { Some(d) } else { None })
        {
            if clauses.len() != 4
                || !clauses.contains(&FirstTies)
                || !clauses.contains(&FrequencyOrder(most))
            {
                return Err(unsupported());
            }
            return Ok(format!(
                "(y{index}.length = {k} ∧ FrequencyResult {most} xs y{index})"
            ));
        }
        let filtered = clauses.contains(&SmallestPositive) || clauses.contains(&LargestPositive);
        let largest = clauses.contains(&Largest) || clauses.contains(&LargestPositive);
        let desc = clauses.contains(&Desc);
        let base = if filtered {
            "(xs.filter positive)"
        } else {
            "xs"
        };
        Ok(format!("Flow.Pick {base} y{index} {k} {largest} {desc}"))
    }

    /// A successful certificate entails existence, in field order, on the
    /// entire admitted domain. No partial list of covered fields is returned.
    pub fn selection_certificate(&self) -> Result<String, String> {
        self.selection_script(false)
    }

    /// Generate a standalone script with reusable universal selection lemmas.
    pub fn incremental_certificate(&self) -> Result<String, String> {
        self.selection_script(true)
    }

    fn selection_script(&self, incremental: bool) -> Result<String, String> {
        use Predicate::*;
        use Stage::*;
        let plan = self.proof_plan(false);
        let mut assumptions = String::new();
        let mut bounds = vec![];
        for c in self.contracts.iter().filter(|c| c.output.is_none()) {
            let (n, expression) = match c.predicate {
                AtLeast(n) => (n, "xs.length"),
                PositiveCount(n) => (n, "xs.countP positive"),
                DistinctCount(n) => (n, "(firstKeys xs).length"),
                _ => return Err(format!("unsupported certified input clause: {}", c.text)),
            };
            write!(assumptions, " (h{} : {n} ≤ {expression})", bounds.len()).unwrap();
            bounds.push(c.predicate);
        }
        let mut vars = vec![];
        let mut results = vec![];
        let mut goals = vec![];
        let mut values = vec![];
        let mut proofs = vec![];
        for (i, (name, slot)) in self.outputs.iter().enumerate() {
            vars.push(format!("y{i}"));
            results.push(format!("({:?}, .vec y{i})", name.as_bytes()));
            goals.push(self.goal(name, *slot, i)?);
            values.push(format!("v{slot}"));
            proofs.push(format!("p{slot}"));
        }
        let mut branches = BTreeMap::new();
        let mut proof = String::from("  rw [← tesseraProof0]\n  let v0 := xs\n");
        if !incremental {
            proof.push_str("  have p0 := Flow.start xs\n");
        }
        let mut trace = String::new();
        let mut stages = vec![Pool(false)];
        for (index, node) in self.nodes.iter().enumerate() {
            let i = index + 1;
            let j = node.source;
            let mut ok = "rfl".to_string();
            let (stage, expr, law) = match (node.op.clone(), stages[j]) {
                (Op::Frequencies, _) if j == 0 => (
                    Table,
                    "frequencyRows xs".into(),
                    Some("Flow.frequencies xs".into()),
                ),
                (Op::KeysByCount { descending }, Table) => (
                    Ranked,
                    format!("(v{j}.mergeSort (rank {descending})).map Prod.fst"),
                    Some(format!("Flow.rankKeys {descending} p{j}")),
                ),
                (Op::Positive, Pool(false)) => (
                    Pool(true),
                    format!("v{j}.filter positive"),
                    Some(format!("Flow.filter p{j}")),
                ),
                (Op::Sort | Op::Reverse, s @ (Pool(_) | Taken(..) | Presented)) => {
                    let (term, rule) = if node.op == Op::Sort {
                        ("mergeSort ascending", "sort")
                    } else {
                        ("reverse", "reverse")
                    };
                    let (next, suffix) = if matches!(s, Pool(_)) {
                        (s, "")
                    } else {
                        (Presented, "Pick")
                    };
                    (
                        next,
                        format!("v{j}.{term}"),
                        Some(format!("Flow.{rule}{suffix} p{j}")),
                    )
                }
                (Op::Take(k), previous @ (Pool(_) | Ranked | Taken(..))) => {
                    let src = if let Taken(src, _) = previous { src } else { j };
                    let (rule, need) = match stages[src] {
                        Pool(false) => ("Flow.take", AtLeast(k)),
                        Pool(true) => ("Flow.take", PositiveCount(k)),
                        Ranked => ("Graph.keys", DistinctCount(k)),
                        _ => return Err("unsupported nested selection".into()),
                    };
                    let (bound, n) = bounds
                        .iter()
                        .enumerate()
                        .find_map(|(idx, b)| match (*b, need) {
                            (AtLeast(n), AtLeast(_))
                            | (PositiveCount(n), PositiveCount(_))
                            | (DistinctCount(n), DistinctCount(_))
                                if n >= k =>
                            {
                                Some((idx, n))
                            }
                            _ => None,
                        })
                        .ok_or_else(|| format!("no matching input bound at %{i}"))?;
                    let h = if matches!(need, PositiveCount(_)) {
                        format!(
                            "(List.countP_eq_length_filter ▸ h{bound} : {n} ≤ (xs.filter positive).length)"
                        )
                    } else {
                        format!("h{bound}")
                    };
                    let call = if incremental {
                        let (name, body) = self.selection_branch(src)?;
                        let call = format!("{name} xs {k}");
                        branches.insert(name, body);
                        call
                    } else {
                        format!("{rule} p{src}")
                    };
                    let bound_proof = if incremental && k == n {
                        h
                    } else {
                        format!("(Nat.le_trans (by decide : {k} ≤ {n}) {h})")
                    };
                    if incremental {
                        writeln!(proof,"  have pair{i} := {call} {bound_proof}\n  have ok{i} := pair{i}.1\n  have p{i} := pair{i}.2").unwrap();
                    } else {
                        writeln!(proof, "  obtain ⟨ok{i}, p{i}⟩ := {call} {bound_proof}").unwrap();
                    }
                    ok = if let Taken(_, cap) = previous {
                        format!(
                            "(Graph.observed (Graph.nested (by decide : {k} ≤ {cap}) ok{j} ok{i}))"
                        )
                    } else {
                        format!("(Graph.observed ok{i})")
                    };
                    (Taken(src, k), format!("v{src}.take {k}"), None)
                }
                _ => return Err(format!("unsupported selection step at %{i}")),
            };
            stages.push(stage);
            writeln!(proof, "  let v{i} := {expr}").unwrap();
            if let Some(law) = law
                && (!incremental || matches!(stage, Presented))
            {
                writeln!(proof, "  have p{i} := {law}").unwrap();
            }
            let kind = if matches!(stage, Table) {
                "rows"
            } else {
                "vec"
            };
            if incremental {
                if trace.is_empty() {
                    trace.push_str("  exact\n");
                }
                writeln!(trace, "    Graph.advance (v := .{kind} v{i}) {ok} <|").unwrap();
            } else {
                writeln!(trace, "  refine Graph.advance (v := .{kind} v{i}) {ok} ?_").unwrap();
            }
        }
        let mut prelude = String::new();
        trace.push_str(if incremental { "    rfl\n" } else { "  rfl\n" });
        if incremental {
            for (name, body) in branches {
                writeln!(
                    prelude,
                    "-- tessera:branch {name}\nopen StableTop\ntheorem {name} {body}"
                )
                .unwrap();
            }
            prelude.push_str("-- tessera:link\n");
        }
        prelude.push_str(&plan.equivalence());
        Ok(format!(
            "{}\ntheorem tesseraProof1 (xs : List Int){assumptions} :\n    ∃ {} : List Int,\n      Graph.run Graph.selectionOps [{}] 1 (Graph.initial xs) [{}] =\n        some [{}] ∧\n      {} := by\n{proof}  refine ⟨{}, ?_, {}⟩\n{trace}",
            prelude,
            vars.join(" "),
            plan.fields,
            plan.after,
            results.join(", "),
            goals.join(" ∧\n      "),
            values.join(", "),
            proofs.join(", ")
        ))
    }
}
