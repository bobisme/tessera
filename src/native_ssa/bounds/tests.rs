use super::{
    guard::{Guard, GuardError, add_entry},
    *,
};
use crate::{
    modules::{Linked, Project},
    native_ssa::{
        eval::{self, EvalError, Limits as EvalLimits, Value},
        tests::{end, one, plain},
    },
};
use std::fs;

mod adversarial;
#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod native;

fn linked(source: &str) -> Linked {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fn.tes");
    fs::write(&path, source).unwrap();
    Project::load(&path).unwrap().link().unwrap()
}

const SCALAR: &str = "f(x, y) : I64 × I64 → I64 ← (x + 1) * (y - 1)\n";
const SCALAR_GUARDS: [Guard; 2] = [
    Guard::Integer {
        parameter: 0,
        low: -1024,
        high: 1024,
    },
    Guard::Integer {
        parameter: 1,
        low: -1024,
        high: 1024,
    },
];

const SCALAR_CASES: [(i64, i64); 12] = [
    (-1024, -1024),
    (-1024, 1024),
    (1024, -1024),
    (1024, 1024),
    (-1025, 1024),
    (1025, 1024),
    (1024, -1025),
    (1024, 1025),
    (i64::MAX, i64::MIN),
    (0, i64::MIN),
    (i64::MAX - 1, 3),
    (i64::MIN, 0),
];

fn int(value: i64) -> Value {
    Constant::I64(value).into()
}

#[test]
fn real_scalar_ssa_proves_all_three_ops_and_retains_ordered_fallback() {
    let linked = linked(SCALAR);
    let production = linked.scalar_plan().unwrap();
    linked
        .with_native_ssa(|module, id| {
            let (guarded, entry) = add_entry(module, id, &SCALAR_GUARDS, 100_000).unwrap();
            let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
            let optimized = candidate.verified().unwrap();
            assert_eq!(candidate.report.retained, 3);
            assert_eq!(candidate.report.removed.len(), 3);
            assert!(candidate.report.removed.iter().all(|(location, proof)| {
                location.function == Some(entry) && matches!(proof, Proof::Operands { .. })
            }));
            let dump = optimized.dump(None);
            for opcode in [
                "wrap.add",
                "wrap.sub",
                "wrap.mul",
                "check interval assumption",
                "original checked path",
            ] {
                assert!(dump.contains(opcode), "{dump}");
            }
            for (x, y) in SCALAR_CASES {
                let args = [int(x), int(y)];
                let original = eval::execute(module, id, &args, &mut [], EvalLimits::default());
                let result = eval::execute(optimized, entry, &args, &mut [], EvalLimits::default());
                assert_eq!(result.outcome, original.outcome, "{args:?}");
                let in_range = (-1024..=1024).contains(&x) && (-1024..=1024).contains(&y);
                assert_eq!(result.blocks.iter().any(|block| block.0 == id), !in_range);

                let expected = production
                    .scalar_plan()
                    .run_ordered(&format!("{x} {y}"), false, None, true, false)
                    .map_err(|error| linked.execution_failure(error));
                match result.outcome {
                    Ok(values) => {
                        let [Value::Scalar(Constant::I64(value))] = values.as_slice() else {
                            panic!("unexpected result {values:?}");
                        };
                        assert_eq!(expected, Ok((format!("⟨result: {value}⟩"), vec![])));
                    }
                    Err(EvalError::Failed { site, lane: None }) => {
                        assert_eq!(expected, Err(optimized.static_failure(site).unwrap()));
                    }
                    other => panic!("unexpected outcome {other:?}"),
                }
            }
        })
        .unwrap();
}

#[test]
fn refuses_untrusted_refinements_and_leaves_float_division_and_budgeted_code_alone() {
    linked(SCALAR)
        .with_native_ssa(|module, id| {
            for guard in [
                Guard::Integer {
                    parameter: 0,
                    low: 2,
                    high: 1,
                },
                Guard::Integer {
                    parameter: 2,
                    low: 0,
                    high: 1,
                },
                Guard::Length {
                    parameter: 0,
                    low: 0,
                    high: 1,
                },
            ] {
                assert!(matches!(
                    add_entry(module, id, &[guard], 100_000),
                    Err(GuardError::InvalidGuard { index: 0 })
                ));
            }
            assert!(matches!(
                add_entry(module, id, &SCALAR_GUARDS, 0),
                Err(GuardError::OverBudget)
            ));
            let (guarded, _) = add_entry(module, id, &SCALAR_GUARDS, 100_000).unwrap();
            let module = guarded.verify().unwrap();
            for limits in [
                Limits {
                    state_cells: 1,
                    work: 100_000,
                },
                Limits {
                    state_cells: 100_000,
                    work: 0,
                },
            ] {
                let candidate = eliminate(module, limits);
                assert_eq!(candidate.report.retained, 6);
                assert_eq!(candidate.report.budget_limited_functions, 2);
                assert_eq!(candidate.verified().unwrap().dump(None), module.dump(None));
            }
        })
        .unwrap();
    for source in [
        "f(x, y) : F64 × F64 → F64 ← x * y\n",
        "f(x, y) : F32 × F32 → F32 ← x - y\n",
        "f(x) : Int → Int ← quotient(x, 2)\n",
    ] {
        linked(source)
            .with_native_ssa(|module, _| {
                let candidate = eliminate(module, Limits::default());
                assert!(candidate.report.removed.is_empty());
                assert_eq!(candidate.verified().unwrap().dump(None), module.dump(None));
            })
            .unwrap();
    }
    let refined = linked("f(x) : Int[0..5] → Int ← x + 1\n");
    let plan = refined.scalar_plan().unwrap();
    assert!(
        plan.scalar_plan()
            .run_ordered("6", false, None, true, false)
            .is_err()
    );
    assert!(
        refined
            .with_native_ssa(|_, _| panic!("refined admission is not implemented"))
            .is_err()
    );
}

const TERM: i64 = i64::MAX / 3;

fn prefix() -> (Module, FunctionId) {
    let mut module = Module::default();
    let arithmetic = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "sum".into(),
            origin: None,
            message: Some("integer overflow".into()),
        })
        .unwrap();
    let bounds = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Bounds,
            operation: "sum".into(),
            origin: None,
            message: None,
        })
        .unwrap();
    let id = module
        .declare(
            "sum",
            Signature {
                params: vec![Type::Buffer(Scalar::I64)],
                results: vec![Type::I64],
                effects: [Effect::ReadMemory].into(),
                can_fail: true,
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let [input] = b.params(b.entry())?[..] else {
                unreachable!()
            };
            let (start, head) = (b.entry(), b.block(&[Type::I64, Type::I64], plain())?);
            let load = b.block(&[], plain())?;
            let add = b.block(&[], plain())?;
            let next = b.block(&[], plain())?;
            let done = b.block(&[], plain())?;
            let invalid = b.block(&[], plain())?;
            let overflow = b.block(&[], plain())?;
            let zero = one(b, start, Op::Const(Constant::I64(0)))?;
            let seed = one(b, start, Op::Const(Constant::I64(0)))?;
            let unit = one(b, start, Op::Const(Constant::I64(1)))?;
            let plus = one(b, start, Op::Const(Constant::I64(TERM)))?;
            let minus = one(b, start, Op::Const(Constant::I64(-TERM)))?;
            let extent = one(b, start, Op::Len(input))?;
            end(b, start, Terminator::Jump(Edge::new(head, [zero, seed])))?;
            let [lane, acc] = b.params(head)?[..] else {
                unreachable!()
            };
            let more = one(b, head, Op::Compare(Compare::Lt, lane, extent))?;
            end(
                b,
                head,
                Terminator::Branch(more, Edge::new(load, []), Edge::new(done, [])),
            )?;
            let loaded = b.emit(load, Op::Load(input, lane), plain())?;
            end(
                b,
                load,
                Terminator::Branch(loaded[1], Edge::new(invalid, []), Edge::new(add, [])),
            )?;
            let negative = one(b, add, Op::Compare(Compare::Lt, loaded[0], zero))?;
            let term = one(b, add, Op::Select(negative, minus, plus))?;
            let updated = b.emit(add, Op::Checked(Math::Add, acc, term), plain())?;
            end(
                b,
                add,
                Terminator::Branch(updated[1], Edge::new(overflow, []), Edge::new(next, [])),
            )?;
            let i = one(b, next, Op::WrapAdd(lane, unit))?;
            end(b, next, Terminator::Jump(Edge::new(head, [i, updated[0]])))?;
            end(b, done, Terminator::Return(vec![acc]))?;
            end(
                b,
                invalid,
                Terminator::Fail {
                    site: bounds,
                    lane: Some(lane),
                },
            )?;
            end(
                b,
                overflow,
                Terminator::Fail {
                    site: arithmetic,
                    lane: Some(lane),
                },
            )
        })
        .unwrap();
    (module, id)
}

const PREFIX_CASES: &[&[i64]] = &[
    &[],
    &[0],
    &[1, 1, 1],
    &[-1, -1, -1],
    &[i64::MIN, i64::MAX, 1],
    &[1, 1, 1, 1],
    &[-1, -1, -1, -1, 1],
    &[1, 1, 1, 1, -1],
    &[1, -1, 1, -1],
];

fn run_prefix(module: Verified<'_>, id: FunctionId, input: &[i64]) -> eval::Execution {
    let mut memory = [eval::Buffer {
        element: Scalar::I64,
        cells: input.iter().copied().map(Constant::I64).collect(),
    }];
    eval::execute(
        module,
        id,
        &[Value::Buffer(0)],
        &mut memory,
        EvalLimits::default(),
    )
}

#[test]
fn length_guard_proves_every_prefix_and_keeps_the_cancellation_failure() {
    let (original, id) = prefix();
    let module = original.verify().unwrap();
    for (max, removed) in [(3, 1), (4, 0)] {
        let (guarded, entry) = add_entry(
            module,
            id,
            &[Guard::Length {
                parameter: 0,
                low: 0,
                high: max,
            }],
            100_000,
        )
        .unwrap();
        let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
        assert_eq!(candidate.report.removed.len(), removed);
        assert_eq!(candidate.report.retained, 2 - removed);
        if removed == 1 {
            assert!(
                matches!(&candidate.report.removed[0], (location, Proof::Prefix { iterations: 3, .. }) if location.function == Some(entry))
            );
        }
        let optimized = candidate.verified().unwrap();
        for input in PREFIX_CASES {
            let expected = run_prefix(module, id, input);
            let found = run_prefix(optimized, entry, input);
            assert_eq!(found.outcome, expected.outcome, "{input:?}");
            assert_eq!(
                found.blocks.iter().any(|block| block.0 == id),
                input.len() as i64 > max
            );
        }
        assert_eq!(
            run_prefix(optimized, entry, &[1, 1, 1, 1, -1]).outcome,
            Err(EvalError::Failed {
                site: SiteId(0),
                lane: Some(3)
            })
        );
    }
}

/// Cleanup insertion turns a failure into an entry to shared releases. The
/// failing block still leaves the loop.
#[test]
fn a_failure_that_unwinds_is_still_an_exit() {
    let (mut module, id) = prefix();
    let blocks = &mut module.functions[id.0].body.as_mut().unwrap().blocks;
    let resume = BlockId(id, blocks.len());
    let mut last = None;
    for block in blocks.iter_mut() {
        let exit = block.exit.as_mut().unwrap();
        if let Some((site, lanes)) = exit.term.failure() {
            exit.term = Terminator::Unwind {
                site,
                lanes: lanes.to_vec(),
                cleanup: Edge::new(resume, []),
            };
            last = Some(block.clone());
        }
    }
    let mut shared = last.unwrap();
    shared.exit.as_mut().unwrap().term = Terminator::Resume;
    blocks.push(shared);
    let guard = Guard::Length {
        parameter: 0,
        low: 0,
        high: 3,
    };
    let (guarded, entry) = add_entry(module.verify().unwrap(), id, &[guard], 100_000).unwrap();
    let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
    assert_eq!(candidate.report.removed.len(), 1);
}

#[test]
fn malformed_induction_and_unsafe_seed_leave_the_prefix_check_in_place() {
    let (original, id) = prefix();
    for (old, new) in [(1, -1), (1, 2), (0, i64::MAX)] {
        let mut module = original.clone();
        let body = module.functions[id.0].body.as_mut().unwrap();
        let entry = &mut body.blocks[0];
        let Terminator::Jump(head) = &entry.exit.as_ref().unwrap().term else {
            unreachable!()
        };
        let seed = head.args[1];
        let constant = entry
            .instructions
            .iter_mut()
            .find(|instruction| {
                if old == 0 {
                    instruction.results == [seed]
                } else {
                    instruction.op == Op::Const(Constant::I64(old))
                }
            })
            .unwrap();
        constant.op = Op::Const(Constant::I64(new));
        let module = module.verify().unwrap();
        let (guarded, entry) = add_entry(
            module,
            id,
            &[Guard::Length {
                parameter: 0,
                low: 0,
                high: 3,
            }],
            100_000,
        )
        .unwrap();
        let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
        assert_eq!(candidate.report.retained, 2, "{old} → {new}");
        assert!(candidate.report.removed.is_empty());
    }
}

#[test]
fn source_guards_do_not_leak_to_joins_or_the_untaken_arm() {
    let source = "f(x) : Int → Int ←\n  y ← if x < 0 then x + 1 else x\n  y + 1\n";
    linked(source)
        .with_native_ssa(|module, id| {
            let candidate = eliminate(module, Limits::default());
            assert_eq!(candidate.report.removed.len(), 1);
            assert_eq!(candidate.report.retained, 1);
            let optimized = candidate.verified().unwrap();
            for x in [i64::MIN, -1, 0, i64::MAX - 1, i64::MAX] {
                let args = [int(x)];
                assert_eq!(
                    eval::execute(module, id, &args, &mut [], EvalLimits::default()),
                    eval::execute(optimized, id, &args, &mut [], EvalLimits::default()),
                );
            }
        })
        .unwrap();
}

#[test]
fn extent_without_element_bounds_does_not_certify_real_array_sum() {
    let program = crate::composite::Program::parse("f : Vec Int n → Int\nf(x) ← sum x\n").unwrap();
    let array = program.native_array(None).unwrap();
    let module = array.verified().unwrap();
    let id = FunctionId(
        module
            .functions
            .iter()
            .position(|function| {
                function.signature.params == [Type::Buffer(Scalar::I64)]
                    && function.signature.results == [Type::I64]
            })
            .unwrap(),
    );
    let (guarded, entry) = add_entry(
        module,
        id,
        &[Guard::Length {
            parameter: 0,
            low: 0,
            high: 3,
        }],
        100_000,
    )
    .unwrap();
    let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
    assert!(candidate.report.removed.is_empty());
    assert_eq!(candidate.report.retained, 2);
    let input = [i64::MAX, 1, -1];
    // Only the sum of the first two needs more than 64 bits.
    assert_eq!(
        program.run_with_failure(&input, false).unwrap(),
        format!("⟨result: {}⟩", i64::MAX)
    );
    let original = run_prefix(module, id, &input);
    assert!(matches!(
        original.outcome,
        Err(EvalError::Failed { lane: Some(1), .. })
    ));
    assert_eq!(
        run_prefix(candidate.verified().unwrap(), entry, &input).outcome,
        original.outcome
    );
}

/// The proof for all words is in `verification/bit-range`.
#[test]
fn the_range_of_common_bits_holds_every_result() {
    for (low, high, c, d) in (-9..9)
        .flat_map(|a| (a..9).map(move |b| (a, b)))
        .flat_map(|(a, b)| (-9..9).flat_map(move |c| (c..9).map(move |d| (a, b, c, d))))
    {
        let (x, y) = (Interval { low, high }, Interval { low: c, high: d });
        let range = x.bit_and(y);
        for (a, b) in (low..=high).flat_map(|a| (c..=d).map(move |b| (a, b))) {
            assert!(
                range.low <= a & b && a & b <= range.high,
                "{a} & {b}: {range}"
            );
        }
        let bound = low >= 0 || c >= 0;
        assert_eq!(range.low == 0, bound, "{x} & {y}: {range}");
    }
}

/// A mask bounds what follows it, so a sum of two masked numbers is not checked.
#[test]
fn arithmetic_on_masked_numbers_needs_no_check() {
    for (mask, retained) in [("255", 0), ("0 - 256", 1)] {
        let source = format!(
            "use std.bits (bitAnd)\nf(x, y) : Int × Int → Int ← bitAnd(x, {mask}) + bitAnd(y, 4611686018427387904)\n"
        );
        linked(&source)
            .with_native_ssa(|module, id| {
                let candidate = eliminate_entry(module, id, Limits::default());
                assert_eq!(candidate.report.retained, retained, "{}", module.dump(None));
                let optimized = candidate.verified().unwrap();
                assert!(optimized.dump(None).contains("bit.and"));
                for (x, y) in SCALAR_CASES {
                    let args = [int(x), int(y)];
                    let run =
                        |module| eval::execute(module, id, &args, &mut [], EvalLimits::default());
                    assert_eq!(run(optimized).outcome, run(module).outcome, "{args:?}");
                }
            })
            .unwrap();
    }
}
