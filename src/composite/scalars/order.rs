use super::Step;
use std::{collections::BTreeMap, fmt, ops::Range};

/// Order is independent of data flow. A step releases its successor only on
/// success; control releases only the selected region and then rejoins it.
#[derive(Clone, Copy)]
pub(super) enum After {
    Entry,
    Success(usize),
    Selected { control: usize, region: usize },
    Repeated(usize),
}

impl fmt::Display for After {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry => f.write_str("after entry"),
            Self::Success(slot) => write!(f, "after success of %{slot}"),
            Self::Selected { control, region } => {
                write!(f, "after %{control} selects region {region}")
            }
            Self::Repeated(control) => write!(f, "during each step of %{control}"),
        }
    }
}

pub(super) struct Ordering {
    after: Vec<After>,
    heads: BTreeMap<(usize, usize), Option<usize>>,
    successors: Vec<Option<usize>>,
}

impl Ordering {
    pub(super) fn new(steps: &[Step]) -> Self {
        let mut after = vec![After::Entry; steps.len()];
        let mut heads = BTreeMap::new();
        let mut successors = vec![None; steps.len()];
        let mut regions = vec![(0..steps.len(), After::Entry)];
        let mut controls = BTreeMap::<_, Vec<_>>::new();
        for (step, node) in steps.iter().enumerate() {
            let blocks = node.op.nested();
            if let Some(first) = blocks.first()
                && first.steps.start < step
            {
                controls.entry(first.steps.start).or_default().push(step);
            }
            for (region, block) in blocks.iter().enumerate() {
                regions.push((
                    block.steps.clone(),
                    if node.op.repeats_region() {
                        After::Repeated(step + 1)
                    } else {
                        After::Selected {
                            control: step + 1,
                            region,
                        }
                    },
                ));
            }
        }
        while let Some((range, entry)) = regions.pop() {
            let mut head = None;
            let mut dependency = entry;
            let mut cursor = range.start;
            while cursor < range.end {
                // Skip the nested regions owned by the outermost control at
                // the cursor. Each region gets a separate success chain.
                let step = controls
                    .get(&cursor)
                    .and_then(|nodes| nodes.iter().rfind(|&&node| node < range.end))
                    .copied()
                    .unwrap_or(cursor);
                after[step] = dependency;
                match dependency {
                    After::Success(slot) => successors[slot - 1] = Some(step),
                    After::Entry | After::Selected { .. } | After::Repeated(_) => head = Some(step),
                }
                dependency = After::Success(step + 1);
                cursor = step + 1;
            }
            heads.insert((range.start, range.end), head);
        }
        Self {
            after,
            heads,
            successors,
        }
    }

    pub(super) fn after(&self, step: usize) -> After {
        self.after[step]
    }

    pub(super) fn steps(&self, range: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.heads[&(range.start, range.end)], |&step| {
            self.successors[step]
        })
    }

    pub(super) fn contains(&self, range: &Range<usize>) -> bool {
        self.heads.contains_key(&(range.start, range.end))
    }
}
