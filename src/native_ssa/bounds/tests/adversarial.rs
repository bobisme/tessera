use super::*;

const ADD: usize = 3;
const NEXT: usize = 4;
const OVERFLOW: usize = 7;

fn block(function: FunctionId, index: usize) -> BlockId {
    BlockId(function, index)
}

fn fresh(body: &mut Body, id: FunctionId, ty: Type) -> ValueId {
    let value = ValueId(id, body.value_types.len());
    body.value_types.push(ty);
    value
}

fn push_block(body: &mut Body, id: FunctionId, params: Vec<ValueId>, term: Terminator) -> BlockId {
    let result = block(id, body.blocks.len());
    body.blocks.push(Block {
        params,
        instructions: Vec::new(),
        exit: Some(Exit {
            term,
            metadata: plain(),
        }),
        metadata: plain(),
    });
    result
}

fn prefix_candidate(
    module: Verified<'_>,
    id: FunctionId,
    min: i64,
    max: i64,
) -> (Module, FunctionId) {
    add_entry(
        module,
        id,
        &[Guard::Length {
            parameter: 0,
            low: min,
            high: max,
        }],
        100_000,
    )
    .unwrap()
}

fn verify_retained(module: &Module, id: FunctionId) {
    let original = module.verify().unwrap();
    let (guarded, entry) = prefix_candidate(original, id, 0, 3);
    let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
    assert!(
        candidate.report.removed.is_empty(),
        "{:?}",
        candidate.report
    );
    assert_eq!(candidate.report.retained, 2);
    let optimized = candidate.verified().unwrap();
    for input in PREFIX_CASES {
        assert_eq!(
            run_prefix(optimized, entry, input).outcome,
            run_prefix(original, id, input).outcome
        );
    }
}

#[test]
fn prefix_refuses_multiple_backedges_nested_loops_and_noncanonical_exit() {
    let (original, id) = prefix();
    for variation in ["two backedges", "nested loop", "indirect early exit"] {
        let mut module = original.clone();
        let body = module.functions[id.0].body.as_mut().unwrap();
        let backedge = body.blocks[NEXT].exit.as_ref().unwrap().term.clone();
        let condition = body.blocks[ADD].instructions[0].results[0];
        match variation {
            "two backedges" => {
                let other = push_block(body, id, vec![], backedge.clone());
                let Terminator::Jump(head) = backedge else {
                    unreachable!()
                };
                body.blocks[NEXT].exit.as_mut().unwrap().term =
                    Terminator::Branch(condition, head, Edge::new(other, []));
            }
            "nested loop" => {
                let done = push_block(body, id, vec![], backedge);
                let again = fresh(body, id, Type::BOOL);
                let yes = fresh(body, id, Type::BOOL);
                let no = fresh(body, id, Type::BOOL);
                let nested = block(id, body.blocks.len());
                push_block(
                    body,
                    id,
                    vec![again],
                    Terminator::Branch(again, Edge::new(nested, [no]), Edge::new(done, [])),
                );
                body.blocks[NEXT]
                    .instructions
                    .extend(
                        [(yes, true), (no, false)].map(|(result, flag)| Instruction {
                            op: Op::Const(Constant::Bool(flag)),
                            results: vec![result],
                            metadata: plain(),
                        }),
                    );
                body.blocks[NEXT].exit.as_mut().unwrap().term =
                    Terminator::Jump(Edge::new(nested, [yes]));
            }
            "indirect early exit" => {
                let failure = body.blocks[OVERFLOW].exit.as_ref().unwrap().term.clone();
                let next = push_block(body, id, vec![], failure);
                body.blocks[OVERFLOW].exit.as_mut().unwrap().term =
                    Terminator::Jump(Edge::new(next, []));
            }
            _ => unreachable!(),
        }
        verify_retained(&module, id);
    }
}

#[test]
fn prefix_refuses_an_accumulator_modified_after_the_checked_update() {
    let (mut module, id) = prefix();
    let body = module.functions[id.0].body.as_mut().unwrap();
    let revised = fresh(body, id, Type::I64);
    let unit = body.blocks[0].instructions[2].results[0];
    let next = &mut body.blocks[NEXT];
    let Terminator::Jump(edge) = &mut next.exit.as_mut().unwrap().term else {
        unreachable!()
    };
    let checked_sum = edge.args[1];
    next.instructions.push(Instruction {
        op: Op::WrapAdd(checked_sum, unit),
        results: vec![revised],
        metadata: plain(),
    });
    edge.args[1] = revised;
    verify_retained(&module, id);
}

#[test]
fn prefix_refuses_induction_that_actually_wraps() {
    let (mut module, id) = prefix();
    let body = module.functions[id.0].body.as_mut().unwrap();
    body.blocks[0].instructions[0].op = Op::Const(Constant::I64(-1));
    body.blocks[0].instructions[2].op = Op::Const(Constant::I64(i64::MIN));
    let invalid = &mut body.blocks[6];
    // Exercise the defined zero payload of an invalid load. In this fixture
    // the first index is -1 and the next wraps to MAX, ending the loop.
    invalid.exit.as_mut().unwrap().term = Terminator::Jump(Edge::new(block(id, ADD), []));
    let original = module.verify().unwrap();
    assert_eq!(run_prefix(original, id, &[1]).outcome, Ok(vec![int(TERM)]));
    verify_retained(&module, id);
}

#[test]
fn immediate_early_return_uses_only_the_prefix_already_accumulated() {
    let (mut module, id) = prefix();
    let body = module.functions[id.0].body.as_mut().unwrap();
    let acc = body.blocks[1].params[1];
    let ignored_tail = push_block(body, id, vec![], Terminator::Return(vec![acc]));
    let condition = body.blocks[ADD].instructions[0].results[0];
    let update = block(id, body.blocks.len());
    let current = &mut body.blocks[ADD];
    let finish = Block {
        params: vec![],
        instructions: current.instructions.split_off(1),
        exit: current.exit.take(),
        metadata: plain(),
    };
    current.exit = Some(Exit {
        term: Terminator::Branch(
            condition,
            Edge::new(ignored_tail, []),
            Edge::new(update, []),
        ),
        metadata: plain(),
    });
    body.blocks.push(finish);

    let module = module.verify().unwrap();
    let (guarded, entry) = prefix_candidate(module, id, 0, 3);
    let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
    assert_eq!(candidate.report.removed.len(), 1);
    let optimized = candidate.verified().unwrap();
    for (input, result) in [([-1, 1, 1], 0), ([1, -1, 1], TERM)] {
        let actual = run_prefix(optimized, entry, &input);
        assert_eq!(actual.outcome, Ok(vec![int(result)]));
        assert_eq!(actual.outcome, run_prefix(module, id, &input).outcome);
        assert!(!actual.blocks.iter().any(|block| block.0 == id));
    }
}

#[test]
fn prefix_accounts_for_near_limit_seeds_without_losing_early_exit() {
    let (original, id) = prefix();
    for (seed, removed) in [
        (i64::MAX - TERM, 1),
        (i64::MAX - TERM + 1, 0),
        (i64::MIN + TERM, 1),
        (i64::MIN + TERM - 1, 0),
    ] {
        let mut module = original.clone();
        module.functions[id.0].body.as_mut().unwrap().blocks[0].instructions[1].op =
            Op::Const(Constant::I64(seed));
        let original = module.verify().unwrap();
        let (guarded, entry) = prefix_candidate(original, id, 1, 1);
        let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
        assert_eq!(candidate.report.removed.len(), removed, "seed {seed}");
        for input in [&[][..], &[1][..], &[-1][..], &[1, -1][..]] {
            let actual = run_prefix(candidate.verified().unwrap(), entry, input);
            assert_eq!(actual.outcome, run_prefix(original, id, input).outcome);
            assert_eq!(
                actual.blocks.iter().any(|block| block.0 == id),
                input.len() != 1
            );
        }
    }
}

#[test]
fn bounds_dataflow_reads_swapped_phi_arguments_in_parallel() {
    let mut module = Module::default();
    let id = module
        .declare(
            "swap",
            Signature {
                results: vec![Type::I64, Type::BOOL],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let start = b.entry();
            let max = one(b, start, Op::Const(Constant::I64(i64::MAX)))?;
            let zero = one(b, start, Op::Const(Constant::I64(0)))?;
            let unit = one(b, start, Op::Const(Constant::I64(1)))?;
            let yes = one(b, start, Op::Const(Constant::Bool(true)))?;
            let no = one(b, start, Op::Const(Constant::Bool(false)))?;
            let head = b.block(&[Type::I64, Type::I64, Type::BOOL], plain())?;
            let done = b.block(&[], plain())?;
            end(
                b,
                start,
                Terminator::Jump(Edge::new(head, [max, zero, yes])),
            )?;
            let [a, b_value, again] = b.params(head)?[..] else {
                unreachable!()
            };
            let result = b.emit(head, Op::Checked(Math::Add, b_value, unit), plain())?;
            end(
                b,
                head,
                Terminator::Branch(
                    again,
                    Edge::new(head, [b_value, a, no]),
                    Edge::new(done, []),
                ),
            )?;
            end(b, done, Terminator::Return(result))
        })
        .unwrap();
    let module = module.verify().unwrap();
    let candidate = eliminate(module, Limits::default());
    assert_eq!(candidate.report.retained, 1);
    let result = eval::execute(
        candidate.verified().unwrap(),
        id,
        &[],
        &mut [],
        EvalLimits::default(),
    );
    assert_eq!(
        result.outcome,
        Ok(vec![int(0), Constant::Bool(true).into()])
    );
}

#[test]
fn overlapping_and_contradictory_guards_preserve_callee_failure_provenance() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    let helper = dir.path().join("helper.tes");
    fs::write(
        &path,
        "use helper (increment)\nmain(x) : Int → Int ← increment(x)\n",
    )
    .unwrap();
    fs::write(&helper, "pub increment(x) : Int → Int ← x + 1\n").unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    linked
        .with_native_ssa(|module, id| {
            for (range, removed) in [((-4, 2), 1), ((-4, -1), 0)] {
                let guards = [
                    Guard::Integer {
                        parameter: 0,
                        low: 0,
                        high: i64::MAX,
                    },
                    Guard::Integer {
                        parameter: 0,
                        low: range.0,
                        high: range.1,
                    },
                ];
                let (guarded, entry) = add_entry(module, id, &guards, 100_000).unwrap();
                let candidate =
                    eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
                assert_eq!(candidate.report.removed.len(), removed);
                let optimized = candidate.verified().unwrap();
                for x in [-4, -1, 0, 1, 2, 3, i64::MAX] {
                    let expected =
                        eval::execute(module, id, &[int(x)], &mut [], EvalLimits::default());
                    let actual =
                        eval::execute(optimized, entry, &[int(x)], &mut [], EvalLimits::default());
                    assert_eq!(actual.outcome, expected.outcome);
                    let entered_fallback = actual.blocks.iter().any(|block| block.0 == id);
                    assert_eq!(entered_fallback, x < 0 || x > range.1);
                    if let Err(EvalError::Failed { site, lane }) = actual.outcome {
                        assert_eq!(lane, None);
                        let diagnostic = optimized.static_failure(site).unwrap();
                        assert_eq!(Some(diagnostic.clone()), module.static_failure(site));
                        assert_eq!(
                            diagnostic.declaration.unwrap().file.as_deref(),
                            Some(helper.as_path())
                        );
                        assert_eq!(
                            diagnostic.call.unwrap().file.as_deref(),
                            Some(path.as_path())
                        );
                    }
                }
            }
        })
        .unwrap();
}

#[test]
fn private_buffer_count_matches_signed_length_at_the_word_boundary() {
    use crate::native_ssa::launcher::array_wire::buffer_count;
    assert_eq!(buffer_count(0), Some(0));
    assert_eq!(buffer_count(1), Some(1));
    if let Ok(max) = usize::try_from(i64::MAX) {
        assert_eq!(buffer_count(max - 1), Some(i64::MAX as u64 - 1));
        assert_eq!(buffer_count(max), Some(i64::MAX as u64));
        assert_eq!(buffer_count(max + 1), None);
        assert_eq!(buffer_count(usize::MAX), None);
    }
    let (module, id) = prefix();
    let original = module.verify().unwrap();
    for (min, max) in [(-1, 3), (3, 2)] {
        assert!(matches!(
            add_entry(
                original,
                id,
                &[Guard::Length {
                    parameter: 0,
                    low: min,
                    high: max
                }],
                100_000
            ),
            Err(GuardError::InvalidGuard { index: 0 })
        ));
    }

    // Opaque UTF-8 uses dedicated runtime helpers, not numeric SSA Len.
    let mut text = Module::default();
    let id = text
        .declare(
            "opaque",
            Signature {
                params: vec![Type::TEXT],
                ..Signature::default()
            },
        )
        .unwrap();
    text.define(id, plain(), |b| {
        end(b, b.entry(), Terminator::Return(vec![]))
    })
    .unwrap();
    assert!(matches!(
        add_entry(
            text.verify().unwrap(),
            id,
            &[Guard::Length {
                parameter: 0,
                low: 0,
                high: 3
            }],
            100_000
        ),
        Err(GuardError::InvalidGuard { index: 0 })
    ));
}
