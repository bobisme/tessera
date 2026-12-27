//! Which expanded bodies to compile once. Equal bodies of the same function form
//! a group, the largest first. One of them becomes a function, and the others
//! become calls of it.
use super::{
    super::{Plan, ScalarOp, Step},
    Region,
    compare::{Body, compare},
    facts::{Part, Space, step},
};
use std::{collections::BTreeMap, ops::Range};

/// Why a body stays expanded although its function has another one.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub(in super::super) enum Reason {
    /// It can perform this effect.
    Effect(&'static str),
    /// It has a step that a shared body does not support.
    Step(&'static str),
    /// Later steps read a value inside it that is not its last one.
    Inside,
    /// Nothing reads its result, so its code does not make it.
    Unused,
    /// Its result views a value that ends with it.
    Escapes,
    /// It takes or returns a file, stream, task or channel.
    Resource,
    /// One of its loops joins one of its caller.
    Joined,
    /// Each turn of the loop that calls it does so at most once.
    Loop,
}

/// Equal bodies, as positions in the plan's regions.
pub(in super::super) struct Group {
    pub body: usize,
    pub copies: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct Policy {
    /// A smaller body is never shared.
    pub least: usize,
    /// A call that a turn of its loop makes at most once keeps its own copy of
    /// the body, if at most this many loops that call such bodies are nested
    /// inside the body. Otherwise every call is shared.
    pub keep: Option<usize>,
}

impl Policy {
    /// What native builds use. A call costs up to about 80 instructions, which
    /// is too much for a helper that a loop calls for each item. A body that
    /// nests more loops runs long enough for its call not to matter, and most
    /// of the repeated code is in such bodies. One that calls a function with a
    /// plan of its own counts as such a body (bn-19tya).
    pub const NATIVE: Self = Self {
        least: 32,
        keep: Some(2),
    };
}

#[derive(Default)]
pub(in super::super) struct Selection {
    /// The largest bodies first.
    pub groups: Vec<Group>,
    /// Bodies that stay expanded, and why.
    #[cfg(test)]
    pub refused: Vec<(usize, Reason)>,
}

impl Selection {
    fn refuse(&mut self, _region: usize, _reason: Reason) {
        #[cfg(test)]
        self.refused.push((_region, _reason));
    }
}

/// By the first step of a body and the step after it.
type Levels = BTreeMap<(usize, usize), usize>;

fn within(inner: &Range<usize>, outer: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

pub(in super::super) fn select(
    plan: &Plan,
    policy: &Policy,
    admit: impl Fn(&Region) -> Result<(), Reason>,
) -> Selection {
    let regions = &plan.regions;
    let known = std::cell::RefCell::new(vec![None; regions.len()]);
    let admit = |at: usize| *known.borrow_mut()[at].get_or_insert_with(|| admit(&regions[at]));
    let steps = |region: usize| regions[region].body..regions[region].end;
    let loops: Vec<_> = plan
        .steps
        .iter()
        .filter(|step| step.op.repeats_region())
        .flat_map(|step| step.op.nested())
        .map(|block| block.steps.clone())
        .collect();
    let arms: Vec<Vec<_>> = plan
        .steps
        .iter()
        .filter(|step| !step.op.repeats_region())
        .map(|step| {
            step.op
                .nested()
                .into_iter()
                .map(|block| block.steps.clone())
                .collect()
        })
        .filter(|arms: &Vec<Range<usize>>| arms.len() > 1)
        .collect();
    let exclusive = |one: &Range<usize>, other: &Range<usize>| {
        arms.iter().any(|arms| {
            let arm = |range| arms.iter().position(|arm| within(range, arm));
            arm(one).zip(arm(other)).is_some_and(|(a, b)| a != b)
        })
    };
    // Only these can be equal. A function with one body has nothing to share.
    let mut kinds: BTreeMap<(std::cmp::Reverse<usize>, usize, &str), Vec<usize>> = BTreeMap::new();
    let mut bodies: BTreeMap<(usize, &str), usize> = BTreeMap::new();
    for (at, region) in regions.iter().enumerate() {
        let size = region.end - region.body;
        if size >= policy.least {
            let kind = (std::cmp::Reverse(size), region.code, region.name.as_str());
            kinds.entry(kind).or_default().push(at);
            *bodies.entry((region.code, &region.name)).or_default() += 1;
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    // Of two bodies with the same steps, the outer one is recorded later.
    kinds.sort_by_key(|((size, ..), all)| (*size, std::cmp::Reverse(*all.last().unwrap())));
    let reads = last_reads(plan);
    // A copy of a body has a copy of each body inside it.
    let candidates: Vec<_> = regions
        .iter()
        .enumerate()
        .filter(|(_, region)| policy.keep.is_some() && region.end - region.body >= policy.least)
        .filter(|(at, region)| {
            let range = region.body..region.end;
            !(range.start + 1..range.end).any(|slot| reads[slot] >= range.end) && admit(*at).is_ok()
        })
        .map(|(_, region)| region.body..region.end)
        .collect();
    let levels = levels(&loops, candidates);
    let mut result = Selection::default();
    let mut replaced: Vec<Range<usize>> = vec![];
    let mut functions: Vec<Range<usize>> = vec![];
    for ((_, code, name), all) in kinds {
        if bodies[&(code, name)] < 2 {
            continue;
        }
        let mut groups: Vec<Vec<usize>> = vec![];
        for at in all {
            let range = steps(at);
            if replaced.iter().any(|outer| within(&range, outer)) {
                continue;
            }
            let inside = (range.start + 1..range.end).any(|slot| reads[slot] >= range.end);
            let usable = match inside {
                true => Err(Reason::Inside),
                false => admit(at),
            };
            if let Err(reason) = usable {
                result.refuse(at, reason);
                continue;
            }
            let body = |region: usize| Body {
                plan,
                region: &regions[region],
            };
            let equal = groups
                .iter()
                .position(|group| compare(body(group[0]), body(at)).is_ok());
            if let Some(group) = equal {
                groups[group].push(at);
                continue;
            }
            groups.push(vec![at]);
        }
        for mut group in groups {
            if let Some(keep) = policy.keep
                && group.len() > 1
            {
                let body = steps(group[0]);
                let level = levels.get(&(body.start, body.end)).copied().unwrap_or(0);
                // The loops of a function that it calls are not in the plan.
                let calls = |step: &Step| matches!(step.op, ScalarOp::Recurse(..));
                let deep = level > keep || plan.steps[body].iter().any(calls);
                // The innermost loop around a call, inside the function that
                // would hold the call.
                let calling = |range: &Range<usize>| {
                    let outer = functions.iter().filter(|outer| within(range, outer));
                    let holder = outer.min_by_key(|outer| outer.len()).cloned();
                    let holder = holder.unwrap_or(0..plan.steps.len());
                    let around = loops
                        .iter()
                        .filter(|one| within(range, one) && within(one, &holder));
                    around.min_by_key(|one| one.len())
                };
                let once = |&at: &usize| {
                    let own = steps(at);
                    calling(&own).is_some_and(|turn| {
                        group.iter().all(|&other| {
                            let other = steps(other);
                            other == own || !within(&other, turn) || exclusive(&own, &other)
                        })
                    })
                };
                let kept: Vec<_> = group
                    .iter()
                    .copied()
                    .filter(|at| !deep && once(at))
                    .collect();
                kept.iter().for_each(|&at| result.refuse(at, Reason::Loop));
                group.retain(|at| !kept.contains(at));
            }
            if group.len() < 2 {
                continue;
            }
            let body = group.remove(0);
            functions.push(steps(body));
            replaced.extend(group.iter().map(|&at| steps(at)));
            result.groups.push(Group {
                body,
                copies: group,
            });
        }
    }
    result
}

/// How many loops inside each candidate are nested around a call of another
/// one, where a loop counts if it calls a candidate that holds the next loop.
fn levels(loops: &[Range<usize>], mut candidates: Vec<Range<usize>>) -> Levels {
    // What is inside a body is smaller, so its number is final before it counts.
    candidates.sort_by_key(|one| (one.len(), one.start));
    candidates.dedup();
    let mut levels = Levels::new();
    for at in 0..candidates.len() {
        let one = &candidates[at];
        let level = levels.get(&(one.start, one.end)).copied().unwrap_or(0);
        let around = loops.iter().filter(|around| within(one, around));
        let Some(inner) = around.min_by_key(|around| around.len()) else {
            continue;
        };
        for outer in &candidates[at + 1..] {
            if within(inner, outer) && inner != outer {
                let known = levels.entry((outer.start, outer.end)).or_default();
                *known = (*known).max(level + 1);
            }
        }
    }
    levels
}

/// The last step that reads each slot. A result is read after all steps.
fn last_reads(plan: &Plan) -> Vec<usize> {
    let mut last = vec![0; plan.slots.len()];
    for (i, one) in plan.steps.iter().enumerate() {
        for (_, part) in step(one, &plan.slots[i + 1]) {
            if let Part::Number(Space::Slot, slot) = part {
                last[slot] = i;
            }
        }
    }
    for closure in plan.closures.values() {
        for &slot in &closure.environment {
            last[slot] = last[slot].max(closure.body.steps.start);
        }
    }
    for (_, slot) in &plan.outputs {
        last[*slot] = usize::MAX;
    }
    last
}
