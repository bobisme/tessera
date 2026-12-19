//! One local proof step per operation. The full recipe is part of the
//! cache key; only the linked quota is universally quantified.
use super::{Claim, ContractSite, Op, Predicate};
use std::fmt::{self, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Filter,
    Sort,
    Reverse,
    Take,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Composition {
    steps: [Option<Step>; 16],
    filtered: bool,
    largest: bool,
    descending: bool,
}

impl Composition {
    pub(super) fn site(
        name: &str,
        ops: &[Op],
        promises: &[Predicate],
        template: bool,
        filtered: bool,
    ) -> Option<ContractSite> {
        use Predicate::*;
        let mut steps = [None; 16];
        let mut positive = false;
        let mut order = None;
        let mut selected = None;
        for (i, op) in ops.iter().enumerate() {
            let step = match op {
                Op::Positive if !positive && selected.is_none() => {
                    positive = true;
                    Step::Filter
                }
                Op::Sort => {
                    order = Some(false);
                    Step::Sort
                }
                Op::Reverse => {
                    order = order.map(|b| !b);
                    Step::Reverse
                }
                Op::Take(k) if selected.is_none() => {
                    selected = Some((*k, order?));
                    Step::Take
                }
                _ => return None,
            };
            *steps.get_mut(i)? = Some(step);
        }
        let (k, largest) = selected?;
        let descending = order?;
        let membership = match (filtered, largest) {
            (true, true) => LargestPositive,
            (true, false) => SmallestPositive,
            (false, true) => Largest,
            (false, false) => Smallest,
        };
        if positive != filtered
            || promises.len() != 2
            || !promises.contains(&membership)
            || !promises.contains(if descending { &Desc } else { &Asc })
        {
            return None;
        }
        Some(ContractSite {
            name: name.into(),
            quota: (!template).then_some(k),
            claim: Claim::Composed(Self {
                steps,
                filtered,
                largest,
                descending,
            }),
        })
    }

    pub(super) fn example(&self) -> String {
        let (bound, base) = if self.filtered {
            ("xs.countP positive", "(xs.filter positive)")
        } else {
            ("xs.length", "xs")
        };
        let mut expr = "xs".to_owned();
        let mut pre = None;
        let mut proof = String::from("  have p0 := Flow.start xs\n");
        let mut last = 0;
        for (i, step) in self.steps.iter().flatten().enumerate() {
            last = i + 1;
            let (term, law) = match step {
                Step::Filter => ("filter positive", "filter"),
                Step::Sort => (
                    "mergeSort ascending",
                    if pre.is_some() { "sortPick" } else { "sort" },
                ),
                Step::Reverse => (
                    "reverse",
                    if pre.is_some() {
                        "reversePick"
                    } else {
                        "reverse"
                    },
                ),
                Step::Take => {
                    pre = Some(expr);
                    expr = "(beforeTake.take k)".into();
                    if self.filtered {
                        proof.push_str("  rw [List.countP_eq_length_filter] at h\n");
                    }
                    writeln!(proof, "  obtain ⟨ok, p{last}⟩ := Flow.take p{i} h").unwrap();
                    continue;
                }
            };
            expr = format!("({expr}.{term})");
            writeln!(proof, "  have p{last} := Flow.{law} p{i}").unwrap();
        }
        let pre = pre.expect("checked recipe has one take");
        format!(
            "example (k : Nat) (xs : List Int) (h : k ≤ {bound}) :\n    let beforeTake := {pre}\n    let ys := {expr}\n    strict k beforeTake = some (beforeTake.take k) ∧\n      ys.length = k ∧ Selects {} {base} ys ∧ Ordered {} ys := by\n{proof}  exact ⟨ok, p{last}⟩",
            self.largest, self.descending
        )
    }
}

impl fmt::Display for Composition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "∀ k: ")?;
        for (i, s) in self.steps.iter().flatten().enumerate() {
            if i > 0 {
                write!(f, " → ")?;
            }
            f.write_str(match s {
                Step::Filter => "positive",
                Step::Reverse => "reverse",
                Step::Sort => "sort",
                Step::Take => "take k",
            })?;
        }
        Ok(())
    }
}
