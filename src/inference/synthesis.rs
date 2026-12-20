//! Extract consequences of successful execution. Never use a proposed
//! precondition as evidence for a new or existing output promise.
use super::*;
use Predicate::*;

#[derive(Debug)]
pub struct Suggestions {
    pub declared: Vec<String>,
    pub promises: Vec<String>,
    pub requirements: Vec<String>,
    pub remaining: Vec<String>,
}

impl State {
    fn promises(&self, g: &Graph) -> Vec<String> {
        let mut lines = Vec::new();
        for (name, id) in &g.outputs {
            let id = *id;
            if g.ty(id) == Ty::Counts {
                continue;
            }
            let mut offer = |p| {
                if self.establishes(id, p)
                    && !g
                        .contracts
                        .iter()
                        .any(|c| c.output.as_ref() == Some(name) && c.predicate == p)
                {
                    lines.push(format!("ensures {name} {p}"));
                }
            };
            if let Some(d) = self.slots[id].dim {
                let b = self.dims[d];
                if b.fixed() {
                    offer(Length(b.min));
                } else {
                    if !self.permutation(self.slots[id]) {
                        offer(InputLength);
                    }
                    if b.min > 0 {
                        offer(AtLeast(b.min));
                    }
                }
                // Suppress vacuous order, uniqueness and element predicates.
                if b.max == 0 {
                    continue;
                }
                if let Some(d) = self.slots[id].ranked {
                    offer(Frequent(d));
                    offer(FrequencyOrder(d));
                    offer(FirstTies);
                    continue;
                }
                if self.permutation(self.slots[id]) {
                    offer(Permutation);
                } else if self.establishes(id, Smallest) {
                    offer(Smallest);
                } else if self.establishes(id, Largest) {
                    offer(Largest);
                } else if self.establishes(id, SmallestPositive) {
                    offer(SmallestPositive);
                } else if self.establishes(id, LargestPositive) {
                    offer(LargestPositive);
                } else {
                    offer(Submultiset);
                }
                if b.max > 1 {
                    if g.ty(id) == Ty::Vector {
                        offer(Distinct);
                    }
                    offer(Asc);
                    offer(Desc);
                }
            }
            if matches!(self.slots[id].positive_selection, Order::Asc | Order::Desc) {
                continue;
            } else if self.establishes(id, Positive) {
                offer(Positive);
            } else {
                offer(Nonnegative);
            }
        }
        lines
    }

    fn required_bounds(&self, initial: &[Bounds]) -> Vec<Clause> {
        let mut extra = Vec::new();
        let mut require = |predicate| {
            extra.push(Clause {
                output: None,
                slot: 0,
                predicate,
                text: format!("requires input {predicate}"),
                line: 0,
            })
        };
        let length = self.dims[0];
        let distinct = self.dims[DISTINCT].min;
        let positive = self.dims[POSITIVE].min;
        // Either count implies a length bound. One distinct key is
        // equivalent to nonemptiness, which is cheaper to check directly.
        if length.fixed() && !initial[0].fixed() {
            require(Length(length.min));
        } else if length.min > initial[0].min
            && length.min > positive
            && (length.min > distinct || distinct == 1)
        {
            require(AtLeast(length.min));
        }
        if distinct > initial[DISTINCT].min && distinct > 1 {
            require(DistinctCount(distinct));
        }
        if positive > initial[POSITIVE].min {
            require(PositiveCount(positive));
        }
        extra
    }
}

impl Graph {
    pub fn suggest(&self) -> Result<Suggestions, String> {
        let mut state = State::new();
        state.assume(self)?;
        let initial = state.dims.clone();
        state.propagate(self)?;
        if let Some(c) = self.contracts.iter().find(|c| {
            c.output.is_some()
                && !state.implies(c)
                && !self.matches_reduction(c)
                && !self.matches_rank(c)
        }) {
            return Err(format!(
                "Cannot establish {}. Run check before adding promises.",
                c.text
            ));
        }
        let promises = state.promises(self);
        let extra = state.required_bounds(&initial);
        let mut replay = State::new();
        replay.assume_with(self, &extra)?;
        replay.propagate(self)?;
        Ok(Suggestions {
            declared: self.contracts.iter().map(|c| c.text.clone()).collect(),
            promises,
            requirements: extra.into_iter().map(|c| c.text).collect(),
            remaining: replay.guards,
        })
    }
}
