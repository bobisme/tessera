//! A benchmark as two functions (bn-194k). `setup` runs the lines above the
//! last and returns the values that the last line uses. `measured` takes those
//! as arguments and is the last line. The launcher calls the first once and the
//! second in a loop, so no compiler sees the inputs of what is measured.
use super::{super::regions::Region, aggregate_calls, *};
use crate::native_ssa::join::join;
use std::ops::Range;

/// Which of the two functions a plan becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Setup,
    Measured,
}

/// A benchmark that native builds can compile.
pub(crate) struct Lowered {
    pub(crate) module: Module,
    pub(crate) contracts: Contracts,
    pub(crate) setup: FunctionId,
    pub(crate) measured: FunctionId,
}

/// Lower a benchmark from two copies of its plan.
pub(crate) fn lower(
    linked: &Linked,
    mut setup: Plan,
    mut measured: Plan,
) -> Result<Lowered, ExecutionFailure> {
    let function = |plan: &mut Plan, part| {
        if linked.only_row_origins() {
            plan.erase_origins();
        }
        plan.keep(part);
        plan.lower_native_values(linked)
    };
    let (mut module, setup, mut contracts) = function(&mut setup, Part::Setup)?;
    let (second, measured, others) = function(&mut measured, Part::Measured)?;
    let moved = join((&mut module, &mut contracts), (second, others)).map_err(invalid_ssa)?;
    Ok(Lowered {
        module,
        contracts,
        setup,
        measured: moved[measured.0],
    })
}

impl Plan {
    /// Leave only one part of a benchmark. Steps and slots keep their numbers.
    fn keep(&mut self, part: Part) {
        let start = self.measured.take().expect("the plan of a benchmark");
        // The last step only marks the end.
        let end = self.steps.len() - 1;
        let result = self.steps[end].src;
        let used = aggregate_calls::captures(
            self,
            &Block {
                steps: start..end,
                result,
            },
        );
        let kept = match part {
            Part::Setup => 0..start,
            Part::Measured => start..end,
        };
        self.steps.truncate(kept.end);
        self.slots.truncate(kept.end + 1);
        let inside = |steps: &Range<usize>| kept.start <= steps.start && steps.end <= kept.end;
        (self.regions).retain(|region: &Region| inside(&(region.body..region.end)));
        self.closures
            .retain(|_, closure| inside(&closure.body.steps));
        self.array_reads.retain(|step| kept.contains(step));
        #[cfg(debug_assertions)]
        self.equal_lengths.retain(|step, _| kept.contains(step));
        // Only the Rust backend and the interpreter read these.
        self.folds = super::super::folding::Folds::plan(&[], &[], Default::default());
        self.data = Default::default();
        self.ranges.clear();
        self.growing.clear();
        self.ordering = None;

        let results = match part {
            Part::Setup => used,
            Part::Measured => {
                self.take_as_arguments(start, &used);
                vec![result]
            }
        };
        let kinds = results.iter().map(|&slot| self.slots[slot].clone());
        self.output_kinds = kinds.collect();
        self.outputs = (results.iter().enumerate())
            .map(|(at, &slot)| (format!("input {}", at + 1), slot))
            .collect();
        self.result_layout = Layout::Tuple(results.into_iter().map(Layout::Leaf).collect());
        self.structured = true;
    }

    /// Replace the steps before `start`. Those that hold a used slot take it as
    /// an argument, and the others do nothing.
    fn take_as_arguments(&mut self, start: usize, used: &[usize]) {
        for index in 0..start {
            let argument = used.iter().position(|&slot| slot == index + 1);
            let step = &mut self.steps[index];
            step.src = 0;
            step.op = match argument {
                Some(argument) => ScalarOp::Argument(argument),
                None => ScalarOp::Constant(Scalar::Unit, None),
            };
            if argument.is_none() {
                self.slots[index + 1] = Kind::Unit;
            }
        }
        self.inputs = used.iter().map(|&slot| self.slots[slot].clone()).collect();
        if let Some(first) = self.inputs.first() {
            self.slots[0] = first.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        modules::Project,
        native_ssa::{Op, OriginId, Terminator},
    };

    /// The first calls a compiled helper three times, which renames its sites, and
    /// compares the extent of its result, whose sites belong to no step. Both
    /// have external functions in common.
    const PROGRAMS: [&str; 2] = [
        "scaled(a: Vec Int n) → Vec Int n ← a + a
first(xs: Seq String) → String ← xs[0]
main(a: Vec Int n, b: Vec Int n, xs: Seq String) → (Vec Int 3, String) ← (scaled(scaled(a) + scaled(b)), first(xs))
",
        "half(n: Int) → Int
  spec
    requires n > 1
  ← quotient(n, 2)
name(xs: Seq String, at: Int) → String ← f\"{xs[at]}.\"
main(xs: Seq String, n: Int) → String ← f\"{name(xs, half(n))}{name(xs, n)}{name(xs, 0)}\"
",
    ];

    #[test]
    fn joined_modules_keep_every_site_origin_and_callee() {
        let lowered = PROGRAMS.map(|source| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("x.tes");
            std::fs::write(&path, source).unwrap();
            let linked = Project::load(&path).unwrap().link().unwrap();
            let program = linked.program_with_origins().unwrap();
            let plan = program.scalar_plan().unwrap();
            plan.lower_native_values(&linked).unwrap()
        });
        for order in [[0, 1], [1, 0], [0, 0]] {
            let [(first, _, first_contracts), (second, _, second_contracts)] =
                order.map(|at| lowered[at].clone());
            let (mut module, mut contracts) = (first.clone(), first_contracts);
            let own: Vec<_> = (0..first.functions.len()).map(FunctionId).collect();
            let moved = join(
                (&mut module, &mut contracts),
                (second.clone(), second_contracts),
            )
            .unwrap();
            module.verify().unwrap().verify_storage(&contracts).unwrap();
            assert_eq!(
                module.common_sites,
                first.common_sites + second.common_sites
            );
            assert_eq!(module.named_sites, 0);
            let names = |id: FunctionId| module.functions[id.0].name.trim_end_matches('\'');
            let mut shifts = 0;
            for (old, ids) in [(&first, &own), (&second, &moved)] {
                let place = |module: &Module, origin: Option<OriginId>| {
                    origin.map(|origin| module.origins[origin.0].clone())
                };
                let same = |a: SiteId, b: SiteId| {
                    let (a, b) = (&old.failure_sites[a.0], &module.failure_sites[b.0]);
                    assert!(a.same_meaning(b), "{a:?} {b:?}");
                    assert_eq!(place(old, a.origin), place(&module, b.origin));
                };
                for (function, &id) in old.functions.iter().zip(ids) {
                    let new = &module.functions[id.0];
                    assert_eq!(names(id), function.name);
                    assert_eq!(new.signature, function.signature);
                    let (Some(body), Some(new)) = (&function.body, &new.body) else {
                        assert!(function.body.is_none() && new.body.is_none());
                        continue;
                    };
                    for (a, b) in body.blocks.iter().zip(&new.blocks) {
                        for (a, b) in a.instructions.iter().zip(&b.instructions) {
                            let places = [(old, a), (&module, b)]
                                .map(|(module, i)| place(module, i.metadata.origin));
                            assert_eq!(places[0], places[1]);
                            if let (Op::Call(a, _), Op::Call(b, _)) = (&a.op, &b.op) {
                                assert_eq!(ids[a.0], *b);
                            }
                        }
                        let [a, b] = [a, b].map(|block| &block.exit.as_ref().unwrap().term);
                        if let (Some((a, _)), Some((b, _))) = (a.failure(), b.failure()) {
                            same(a, b);
                        }
                        if let (
                            Terminator::TryCall {
                                sites: Some(a),
                                callee: from,
                                ..
                            },
                            Terminator::TryCall {
                                sites: Some(b),
                                callee: to,
                                ..
                            },
                        ) = (a, b)
                        {
                            shifts += 1;
                            assert_eq!((a.count, ids[from.0]), (b.count, *to));
                            for (a, b) in [(a.source(), b.source()), (a.target(), b.target())] {
                                a.zip(b).for_each(|(a, b)| same(SiteId(a), SiteId(b)));
                            }
                        }
                    }
                }
            }
            assert!(shifts > 0 && module.common_sites > 0, "{shifts}");
        }
    }
}
