use super::{builder::Builder, *};

/// `i64.to_f64` or `i64.to_f32`, with a C `main` that checks the rounding.
pub(super) fn conversion_fixture(ty: Type) -> (Module, FunctionId, String) {
    use std::fmt::Write;
    let mut module = Module::default();
    let id = module
        .declare(
            "convert",
            Signature {
                params: vec![Type::I64],
                results: vec![ty],
                ..Signature::default()
            },
        )
        .unwrap();
    let single = ty == Type::F32;
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let op = if single { Op::I64ToF32 } else { Op::I64ToF64 };
            let output = one(b, entry, op(input))?;
            end(b, entry, Terminator::Return(vec![output]))
        })
        .unwrap();
    let mut main = String::from("int main(void) { uint64_t in, out, failure[3];\n");
    for value in [
        i64::MIN,
        -9_007_199_254_740_993,
        -1,
        0,
        16_777_217,
        // Rounding to binary64 first would give the other neighbour.
        (1 << 60) + (1 << 36) + 1,
        9_007_199_254_740_993,
        i64::MAX,
    ] {
        let bits = if single {
            u64::from((value as f32).to_bits())
        } else {
            (value as f64).to_bits()
        };
        writeln!(main, "in = UINT64_C({}); assert(tessera_fn_{}(&in, &out, failure) == 0); assert(out == UINT64_C({}));",
            value as u64, id.0, bits).unwrap();
    }
    main.push_str("return 0; }\n");
    (module, id, main)
}

/// `checked.f32_to_i64` returning `(value, failed)`, with a C `main` that
/// checks each emitted result against the reference evaluator.
pub(super) fn f32_to_i64_fixture() -> (Module, FunctionId, String) {
    use std::fmt::Write;
    let mut module = Module::default();
    let id = module
        .declare(
            "token",
            Signature {
                params: vec![Type::F32],
                results: vec![Type::I64, Type::BOOL],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let results = b.emit(entry, Op::CheckedFloatToI64(input), plain())?;
            end(b, entry, Terminator::Return(results))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    let mut main = String::from("int main(void) { uint64_t in, out[2], failure[3];\n");
    let two_63 = -(i64::MIN as f32);
    for (value, expected) in [
        (0.0, Some(0)),
        (-0.0, Some(0)),
        (1.0, Some(1)),
        (-1.0, Some(-1)),
        (8_388_607.0, Some(8_388_607)),
        (16_777_216.0, Some(16_777_216)),
        (-two_63, Some(i64::MIN)),
        (two_63.next_down(), Some(two_63.next_down() as i64)),
        (0.5, None),
        (-0.5, None),
        (8_388_607.5, None),
        (f32::from_bits(1), None),
        (two_63, None),
        ((-two_63).next_down(), None),
        (f32::MAX, None),
        (f32::MIN, None),
    ] {
        let args = [Constant::F32(f32::to_bits(value)).into()];
        let run = eval::execute(verified, id, &args, &mut [], eval::Limits::default());
        let [
            eval::Value::Scalar(Constant::I64(converted)),
            eval::Value::Scalar(Constant::Bool(failed)),
        ] = run.outcome.unwrap()[..]
        else {
            unreachable!("conversion fixture results")
        };
        assert_eq!((!failed).then_some(converted), expected, "{value:?}");
        assert!(!failed || converted == 0);
        writeln!(main, "in = UINT64_C({}); assert(tessera_fn_{}(&in, out, failure) == 0); assert(out[0] == UINT64_C({}) && out[1] == {});",
            value.to_bits(), id.0, converted as u64, u8::from(failed)).unwrap();
    }
    main.push_str("return 0; }\n");
    (module, id, main)
}

/// `checked.exp` returning `(value, failed)`, with a C `main` that checks
/// each emitted result against the reference evaluator (`f64::exp`) bits.
/// The object imports `exp`; link it with `-lm`.
pub(super) fn exp_fixture() -> (Module, FunctionId, String) {
    use std::fmt::Write;
    let mut module = Module::default();
    let id = module
        .declare(
            "exp",
            Signature {
                params: vec![Type::F64],
                results: vec![Type::F64, Type::BOOL],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let results = b.emit(entry, Op::CheckedExp(input), plain())?;
            end(b, entry, Terminator::Return(results))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    let mut main = String::from("int main(void) { uint64_t in, out[2], failure[3];\n");
    for value in [
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        1e-300,
        5e-324,
        700.0,
        709.782712893384,
        709.7827128933841,
        710.0,
        1e300,
        f64::MAX,
        -708.3964185322641,
        -745.1332191019411,
        -746.0,
        f64::MIN,
    ] {
        let args = [Constant::F64(f64::to_bits(value)).into()];
        let run = eval::execute(verified, id, &args, &mut [], eval::Limits::default());
        let [
            eval::Value::Scalar(Constant::F64(bits)),
            eval::Value::Scalar(Constant::Bool(failed)),
        ] = run.outcome.unwrap()[..]
        else {
            unreachable!("exp fixture results")
        };
        let reference = value.exp();
        assert_eq!(failed, !reference.is_finite(), "{value:?}");
        assert_eq!(bits, if failed { 0 } else { reference.to_bits() });
        writeln!(main, "in = UINT64_C({}); assert(tessera_fn_{}(&in, out, failure) == 0); assert(out[0] == UINT64_C({bits}) && out[1] == {});",
            value.to_bits(), id.0, u8::from(failed)).unwrap();
    }
    main.push_str("return 0; }\n");
    (module, id, main)
}

/// `checked.sqrt`, `checked.hypot` and `sign.bit` at both widths, with a C
/// `main` that checks each emitted result against the reference `f64` and
/// `f32` methods. The object imports only `hypot`; link it with `-lm`.
pub(super) fn real_ops_fixture() -> (Module, Vec<FunctionId>, String) {
    use std::fmt::Write;
    let mut module = Module::default();
    let mut define =
        |name: &str, params: Vec<Type>, results: Vec<Type>, op: fn(&[ValueId]) -> Op| {
            let signature = Signature {
                params,
                results,
                ..Signature::default()
            };
            let id = module.declare(name, signature).unwrap();
            module
                .define(id, plain(), |b| {
                    let entry = b.entry();
                    let op = op(b.params(entry)?);
                    let results = b.emit(entry, op, plain())?;
                    end(b, entry, Terminator::Return(results))
                })
                .unwrap();
            id
        };
    let checked = vec![Type::F64, Type::BOOL];
    let sqrt = define("sqrt", vec![Type::F64], checked.clone(), |p| {
        Op::CheckedSqrt(p[0])
    });
    let sqrt32 = define(
        "sqrt32",
        vec![Type::F32],
        vec![Type::F32, Type::BOOL],
        |p| Op::CheckedSqrt(p[0]),
    );
    let whole = define("whole", vec![Type::F64], vec![Type::I64, Type::BOOL], |p| {
        Op::CheckedFloatToI64(p[0])
    });
    let hypot = define("hypot", vec![Type::F64; 2], checked, |p| {
        Op::CheckedHypot(p[0], p[1])
    });
    let sign64 = define("sign64", vec![Type::F64], vec![Type::BOOL], |p| {
        Op::SignBit(p[0])
    });
    let sign32 = define("sign32", vec![Type::F32], vec![Type::BOOL], |p| {
        Op::SignBit(p[0])
    });
    let narrow = define(
        "narrow",
        vec![Type::F64],
        vec![Type::F32, Type::BOOL],
        |p| Op::CheckedF64ToF32(p[0]),
    );
    let widen = define("widen", vec![Type::F32], vec![Type::F64], |p| {
        Op::F32ToF64(p[0])
    });
    let verified = module.verify().unwrap();
    let mut main = String::from("int main(void) { uint64_t in[2], out[2], failure[3];\n");
    let mut case = |id: FunctionId, args: &[Constant], expected: &[u64]| {
        let word = |value: Constant| match value {
            Constant::F64(bits) => bits,
            Constant::F32(bits) => bits.into(),
            Constant::Bool(value) => value.into(),
            Constant::I64(value) => value as u64,
        };
        let values: Vec<_> = args.iter().copied().map(eval::Value::from).collect();
        let run = eval::execute(verified, id, &values, &mut [], eval::Limits::default());
        let results = run.outcome.unwrap().into_iter().map(|value| match value {
            eval::Value::Scalar(value) => word(value),
            _ => unreachable!("scalar fixture"),
        });
        assert_eq!(results.collect::<Vec<_>>(), expected, "{args:?}");
        for (i, &arg) in args.iter().enumerate() {
            write!(main, "in[{i}] = UINT64_C({}); ", word(arg)).unwrap();
        }
        write!(main, "assert(tessera_fn_{}(in, out, failure) == 0);", id.0).unwrap();
        for (i, bits) in expected.iter().enumerate() {
            write!(main, " assert(out[{i}] == UINT64_C({bits}));").unwrap();
        }
        main.push('\n');
    };
    let expect = |value: f64| {
        if value.is_finite() {
            [value.to_bits(), 0]
        } else {
            [0, 1]
        }
    };
    let values = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        2.0,
        3.0,
        0.1,
        1e-5f64.sqrt(),
        5e-324,
        -5e-324,
        2.2250738585072014e-308,
        1e154,
        1.3e154,
        1.7e308,
        f64::MAX,
        f64::MIN,
    ];
    let two_63 = -(i64::MIN as f64);
    for (x, expected) in [
        (0.0, Some(0)),
        (-0.0, Some(0)),
        (-1.0, Some(-1)),
        (9_007_199_254_740_993.0, Some(9_007_199_254_740_992)),
        (-two_63, Some(i64::MIN)),
        (two_63.next_down(), Some(9_223_372_036_854_774_784)),
        (two_63, None),
        ((-two_63).next_down(), None),
        (0.5, None),
        (-4_503_599_627_370_495.5, None),
        (5e-324, None),
        (f64::MAX, None),
        (f64::MIN, None),
    ] {
        let expected = expected.map_or([0, 1], |value: i64| [value as u64, 0]);
        case(whole, &[Constant::F64(f64::to_bits(x))], &expected);
    }
    // Each F32 and the points halfway to its neighbours, and what is next to
    // those. A half goes to the neighbour whose last bit is zero.
    let half = |x: f32| (f64::from(x) + f64::from(x.next_up())) / 2.0;
    let least = f64::from(f32::from_bits(1));
    // Halfway from the largest F32 to the power of two after it.
    let beyond = f64::from(f32::MAX) + 2f64.powi(103);
    for (x, expected) in [
        (0.0, Some(0.0)),
        (0.1, Some(0.1)),
        (half(1.0), Some(1.0)),
        (half(1.0).next_up(), Some(1f32.next_up())),
        (half(1f32.next_up()), Some(1f32.next_up().next_up())),
        (half(1f32.next_up()).next_down(), Some(1f32.next_up())),
        (16_777_217.0, Some(16_777_216.0)),
        (16_777_219.0, Some(16_777_220.0)),
        // Subnormal results, and the least one.
        (f32::MIN_POSITIVE.into(), Some(f32::MIN_POSITIVE)),
        (half(f32::MIN_POSITIVE.next_down()), Some(f32::MIN_POSITIVE)),
        (least * 2.5, Some(f32::from_bits(2))),
        (least * 3.5, Some(f32::from_bits(4))),
        (least * 1.5, Some(f32::from_bits(2))),
        (least, Some(f32::from_bits(1))),
        ((least / 2.0).next_up(), Some(f32::from_bits(1))),
        (least / 2.0, Some(0.0)),
        (f64::from_bits(1), Some(0.0)),
        // The largest ones.
        (f32::MAX.into(), Some(f32::MAX)),
        (beyond.next_down(), Some(f32::MAX)),
        (beyond, None),
        (f64::MAX, None),
    ] {
        for (x, expected) in [(x, expected), (-x, expected.map(|value: f32| -value))] {
            let bits = expected.map_or([0, 1], |value| [value.to_bits().into(), 0]);
            case(narrow, &[Constant::F64(x.to_bits())], &bits);
            if let Some(value) = expected {
                let wide = f64::from(value).to_bits();
                case(widen, &[Constant::F32(value.to_bits())], &[wide]);
            }
        }
    }
    for x in values {
        let constant = Constant::F64(x.to_bits());
        case(sqrt, &[constant], &expect(x.sqrt()));
        case(sign64, &[constant], &[x.is_sign_negative().into()]);
        let single = x.clamp(f32::MIN.into(), f32::MAX.into()) as f32;
        let expected = [single.is_sign_negative().into()];
        case(sign32, &[Constant::F32(single.to_bits())], &expected);
        let root = single.sqrt();
        let expected = match root.is_finite() {
            true => [root.to_bits().into(), 0],
            false => [0, 1],
        };
        case(sqrt32, &[Constant::F32(single.to_bits())], &expected);
        for y in values {
            let args = [constant, Constant::F64(y.to_bits())];
            case(hypot, &args, &expect(x.hypot(y)));
        }
    }
    // No checked program has these, but the flag must not depend on that.
    for x in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, -f64::NAN] {
        let (id, bits) = (narrow.0, x.to_bits());
        writeln!(main, "in[0] = UINT64_C({bits}); assert(tessera_fn_{id}(in, out, failure) == 0); assert(out[0] == 0 && out[1] == 1);").unwrap();
    }
    main.push_str("return 0; }\n");
    (
        module,
        vec![sqrt, sqrt32, whole, hypot, sign64, sign32, narrow, widen],
        main,
    )
}

/// F32 `checked.exp` and `checked.log`, checked like `exp_fixture`. The object
/// imports `expf` and `logf`.
pub(super) fn float_math_fixture() -> (Module, Vec<FunctionId>, String) {
    use std::fmt::Write;
    type Case = (&'static str, fn(ValueId) -> Op, fn(f32) -> f32);
    let cases: [Case; 2] = [
        ("expf", Op::CheckedExp, f32::exp),
        ("logf", Op::CheckedLog, f32::ln),
    ];
    let mut module = Module::default();
    let ids = cases.map(|(name, op, _)| {
        let signature = Signature {
            params: vec![Type::F32],
            results: vec![Type::F32, Type::BOOL],
            ..Signature::default()
        };
        let id = module.declare(name, signature).unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let input = b.params(entry)?[0];
                let results = b.emit(entry, op(input), plain())?;
                end(b, entry, Terminator::Return(results))
            })
            .unwrap();
        id
    });
    let verified = module.verify().unwrap();
    let mut main = String::from("int main(void) { uint64_t in, out[2], failure[3];\n");
    let edges = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        f32::from_bits(1),
        88.72283,
        88.72284,
        -87.33655,
        -103.97208,
        -104.0,
        f32::MAX,
        f32::MIN,
    ];
    // Bit patterns of every exponent and both signs.
    let sweep = (0..u32::MAX)
        .step_by(1_677_721)
        .map(f32::from_bits)
        .filter(|x| x.is_finite());
    for value in edges.into_iter().chain(sweep) {
        for (id, (.., reference)) in ids.iter().zip(cases) {
            let args = [Constant::F32(value.to_bits()).into()];
            let run = eval::execute(verified, *id, &args, &mut [], eval::Limits::default());
            let expected = reference(value);
            let failed = !expected.is_finite();
            let bits = if failed { 0 } else { expected.to_bits() };
            let [
                eval::Value::Scalar(Constant::F32(result)),
                eval::Value::Scalar(Constant::Bool(flag)),
            ] = run.outcome.unwrap()[..]
            else {
                unreachable!("F32 math fixture results")
            };
            assert_eq!((result, flag), (bits, failed), "{value:?}");
            writeln!(main, "in = {}; assert(tessera_fn_{}(&in, out, failure) == 0); assert(out[0] == {bits} && out[1] == {});",
                value.to_bits(), id.0, u8::from(failed)).unwrap();
        }
    }
    main.push_str("return 0; }\n");
    (module, ids.into(), main)
}

#[test]
fn checked_exp_and_log_name_their_c_functions() {
    let define = |ty: Type, op: fn(ValueId) -> Op| {
        let mut module = Module::default();
        let signature = Signature {
            params: vec![ty],
            results: vec![ty, Type::BOOL],
            ..Signature::default()
        };
        let id = module.declare("f", signature).unwrap();
        module.define(id, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let results = b.emit(entry, op(input), plain())?;
            end(b, entry, Terminator::Return(results))
        })?;
        let verified = module.verify().unwrap();
        let symbols: Vec<_> = verified.libm().into_iter().collect();
        Ok::<_, Error>((symbols, verified.dump(None)))
    };
    let exp: fn(ValueId) -> Op = Op::CheckedExp;
    let log: fn(ValueId) -> Op = Op::CheckedLog;
    for (ty, op, symbol, text) in [
        (Type::F64, exp, "exp", "= checked.exp %"),
        (Type::F32, exp, "expf", "= checked.exp %"),
        (Type::F32, log, "logf", "= checked.log %"),
    ] {
        let (symbols, dump) = define(ty, op).unwrap();
        assert_eq!(symbols, [(symbol, (ty, 1))]);
        assert!(dump.contains(text), "{dump}");
    }
    assert!(define(Type::I64, exp).is_err());
    // No program needs a binary64 logarithm yet, and no launcher has one.
    for ty in [Type::F64, Type::I64] {
        let error = define(ty, log).unwrap_err();
        assert!(matches!(error.kind, Problem::Type { .. }), "{ty}: {error}");
    }
}

pub(super) fn plain() -> Metadata {
    Metadata::default()
}

pub(super) fn one(builder: &mut Builder<'_>, block: BlockId, op: Op) -> Result<ValueId, Error> {
    Ok(builder.emit(block, op, plain())?[0])
}

pub(super) fn end(
    builder: &mut Builder<'_>,
    block: BlockId,
    term: Terminator,
) -> Result<(), Error> {
    builder.terminate(block, term, plain())
}

pub(super) fn nested_loops() -> Module {
    let mut module = Module::default();
    let function = module
        .declare(
            "nested",
            Signature {
                params: vec![Type::I64, Type::I64],
                results: vec![Type::I64],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(function, plain(), |b| {
            let start = b.entry();
            let [outer_limit, inner_limit] = *b.params(start)? else {
                unreachable!()
            };
            let zero = one(b, start, Op::Const(Constant::I64(0)))?;
            let one_value = one(b, start, Op::Const(Constant::I64(1)))?;
            let outer = b.block(&[Type::I64, Type::I64], plain())?;
            let inner = b.block(&[Type::I64, Type::I64], plain())?;
            let inner_step = b.block(&[], plain())?;
            let outer_step = b.block(&[], plain())?;
            let done = b.block(&[], plain())?;
            end(b, start, Terminator::Jump(Edge::new(outer, [zero, zero])))?;

            let [i, total] = *b.params(outer)? else {
                unreachable!()
            };
            let more_outer = one(b, outer, Op::Compare(Compare::Lt, i, outer_limit))?;
            end(
                b,
                outer,
                Terminator::Branch(
                    more_outer,
                    Edge::new(inner, [zero, total]),
                    Edge::new(done, []),
                ),
            )?;

            let [j, acc] = *b.params(inner)? else {
                unreachable!()
            };
            let more_inner = one(b, inner, Op::Compare(Compare::Lt, j, inner_limit))?;
            end(
                b,
                inner,
                Terminator::Branch(
                    more_inner,
                    Edge::new(inner_step, []),
                    Edge::new(outer_step, []),
                ),
            )?;
            let j_next = one(b, inner_step, Op::WrapAdd(j, one_value))?;
            let acc_next = one(b, inner_step, Op::WrapAdd(acc, one_value))?;
            end(
                b,
                inner_step,
                Terminator::Jump(Edge::new(inner, [j_next, acc_next])),
            )?;

            let i_next = one(b, outer_step, Op::WrapAdd(i, one_value))?;
            end(
                b,
                outer_step,
                Terminator::Jump(Edge::new(outer, [i_next, acc])),
            )?;
            end(b, done, Terminator::Return(vec![total]))
        })
        .unwrap();
    module
}

#[test]
fn builder_constructs_deterministic_nested_loops() {
    let module = nested_loops();
    assert_eq!(module, nested_loops());
    let body = module.functions[0].body.as_ref().unwrap();
    assert_eq!(body.blocks.len(), 6);
    assert_eq!(body.value_types.len(), 13);
    assert_eq!(
        body.blocks[1].params,
        [ValueId(FunctionId(0), 4), ValueId(FunctionId(0), 5)]
    );
}

#[test]
fn builder_constructs_lazy_branch_with_multiple_call_results() {
    let mut module = Module::default();
    let buffer = Type::Buffer(Scalar::I64);
    let host = module
        .declare(
            "host",
            Signature {
                params: vec![buffer],
                results: vec![Type::I64, Type::BOOL],
                effects: [Effect::Host, Effect::WriteMemory].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    let function = module
        .declare(
            "choose",
            Signature {
                params: vec![Type::BOOL, buffer],
                results: vec![Type::I64, Type::BOOL],
                effects: [Effect::Host, Effect::WriteMemory].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(function, plain(), |b| {
            let start = b.entry();
            let [cond, input] = *b.params(start)? else {
                unreachable!()
            };
            let call = b.block(&[], plain())?;
            let no = b.block(&[], plain())?;
            let join = b.block(&[Type::I64, Type::BOOL], plain())?;
            end(
                b,
                start,
                Terminator::Branch(cond, Edge::new(call, []), Edge::new(no, [])),
            )?;
            let results = b.emit(call, Op::Call(host, vec![input]), plain())?;
            assert_eq!(results.len(), 2);
            end(b, call, Terminator::Jump(Edge::new(join, results)))?;
            let zero = one(b, no, Op::Const(Constant::I64(0)))?;
            end(b, no, Terminator::Jump(Edge::new(join, [zero, cond])))?;
            end(b, join, Terminator::Return(b.params(join)?.to_vec()))
        })
        .unwrap();
}

#[test]
fn malformed_builder_input_is_recoverable_and_does_not_consume_ids() {
    let mut module = Module::default();
    let function = module
        .declare(
            "retry",
            Signature {
                params: vec![Type::I64],
                results: vec![Type::I64],
                ..Signature::default()
            },
        )
        .unwrap();
    let error = module.define(function, plain(), |_| Ok(())).unwrap_err();
    assert_eq!(error.kind, Problem::MissingTerminator);
    assert!(module.functions[0].body.is_none());
    module
        .define(function, plain(), |b| {
            let start = b.entry();
            let input = b.params(start)?[0];
            let join = b.block(&[Type::I64], plain())?;
            let err = end(b, start, Terminator::Jump(Edge::new(join, []))).unwrap_err();
            assert_eq!(
                err.kind,
                Problem::Arity {
                    role: "edge arguments",
                    expected: 1,
                    actual: 0
                }
            );
            let unknown = ValueId(FunctionId(1), input.1);
            let err = b
                .emit(start, Op::WrapAdd(input, unknown), plain())
                .unwrap_err();
            assert_eq!(err.kind, Problem::MissingValue(unknown));
            let add = one(b, start, Op::WrapAdd(input, input))?;
            assert_eq!(add, ValueId(function, 2));
            end(b, start, Terminator::Jump(Edge::new(join, [add])))?;
            let err = b
                .emit(start, Op::Const(Constant::Bool(true)), plain())
                .unwrap_err();
            assert_eq!(err.kind, Problem::AfterTerminator);
            end(b, join, Terminator::Return(b.params(join)?.to_vec()))
        })
        .unwrap();
}

fn body_mut(module: &mut Module) -> &mut Body {
    module.functions[0].body.as_mut().unwrap()
}

#[test]
fn verifier_rejects_invalid_definitions_and_edges_after_edits() {
    let original = nested_loops();
    original.verify().unwrap();

    let mut edited = original.clone();
    body_mut(&mut edited).blocks[0].instructions.swap(0, 1);
    edited.verify().unwrap();

    let function = FunctionId(0);
    let mut edited = original.clone();
    body_mut(&mut edited).blocks[0].instructions[0].op =
        Op::WrapAdd(ValueId(function, 3), ValueId(function, 3));
    let error = edited.verify().unwrap_err();
    assert_eq!(
        error.to_string(),
        "fn0: bb0: instruction 0: %3 does not dominate its use"
    );

    let mut edited = original.clone();
    body_mut(&mut edited).blocks[5].exit.as_mut().unwrap().term =
        Terminator::Return(vec![ValueId(function, 12)]);
    let error = edited.verify().unwrap_err();
    assert_eq!(error.to_string(), "fn0: bb5: %12 does not dominate its use");

    let mut edited = original.clone();
    body_mut(&mut edited).blocks[3].exit.as_mut().unwrap().term =
        Terminator::Jump(Edge::new(BlockId(function, 2), [ValueId(function, 10)]));
    let error = edited.verify().unwrap_err();
    assert_eq!(
        error.kind,
        Problem::Arity {
            role: "edge arguments",
            expected: 2,
            actual: 1
        }
    );
    assert_eq!(error.location.block, Some(BlockId(function, 3)));

    let mut edited = original.clone();
    body_mut(&mut edited).blocks[0].instructions[1].results[0] = ValueId(function, 2);
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::DuplicateValue(ValueId(function, 2))
    );

    let mut edited = original.clone();
    body_mut(&mut edited).value_types.push(Type::BOOL);
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::UndefinedValue(ValueId(function, 13))
    );

    let mut edited = original.clone();
    body_mut(&mut edited).blocks[5].exit = None;
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::MissingTerminator
    );

    let mut edited = original;
    body_mut(&mut edited).blocks[0].exit.as_mut().unwrap().term =
        Terminator::Jump(Edge::new(BlockId(function, 5), []));
    let error = edited.verify().unwrap_err();
    assert_eq!(error.kind, Problem::Unreachable);
    assert_eq!(error.location.block, Some(BlockId(function, 1)));
}

#[test]
fn verifier_checks_checked_results_edges_returns_and_failure_sites() {
    let mut module = Module::default();
    let fail = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "add".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    let function = module
        .declare(
            "checked",
            Signature {
                params: vec![Type::I64, Type::I64],
                results: vec![Type::I64],
                can_fail: true,
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(function, plain(), |b| {
            let start = b.entry();
            let [lhs, rhs] = *b.params(start)? else {
                unreachable!()
            };
            let success = b.block(&[Type::I64], plain())?;
            let failure = b.block(&[], plain())?;
            let results = b.emit(start, Op::Checked(Math::Add, lhs, rhs), plain())?;
            end(
                b,
                start,
                Terminator::Branch(
                    results[1],
                    Edge::new(failure, []),
                    Edge::new(success, [results[0]]),
                ),
            )?;
            end(b, success, Terminator::Return(b.params(success)?.to_vec()))?;
            end(
                b,
                failure,
                Terminator::Fail {
                    site: fail,
                    lane: Some(rhs),
                },
            )
        })
        .unwrap();
    module.verify().unwrap();

    let mut edited = module.clone();
    body_mut(&mut edited).value_types[4] = Type::I64;
    assert_eq!(
        edited.verify().unwrap_err().to_string(),
        "fn0: bb0: instruction 0: %4: expected bool, got i64"
    );

    let mut edited = module.clone();
    let Terminator::Branch(_, _, success) =
        &mut body_mut(&mut edited).blocks[0].exit.as_mut().unwrap().term
    else {
        unreachable!()
    };
    success.args[0] = ValueId(function, 4);
    assert_eq!(
        edited.verify().unwrap_err().to_string(),
        "fn0: bb0: %4: expected i64, got bool"
    );

    let mut edited = module.clone();
    body_mut(&mut edited).blocks[1].exit.as_mut().unwrap().term = Terminator::Return(vec![]);
    assert_eq!(
        edited.verify().unwrap_err().to_string(),
        "fn0: bb1: return: expected 1 values, got 0"
    );

    let mut edited = module.clone();
    edited.failure_sites.clear();
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::MissingSite(fail)
    );

    module.functions[function.0].signature.can_fail = false;
    assert_eq!(
        module.verify().unwrap_err().kind,
        Problem::UndeclaredFailure
    );
}

#[test]
fn paired_failure_lanes_are_checked_and_evaluated_in_order() {
    let mut module = Module::default();
    let signature = Signature {
        params: vec![Type::I64, Type::I64],
        can_fail: true,
        ..Signature::default()
    };
    let function = module.declare("range", signature).unwrap();
    let site = SiteId(0);
    module.failure_sites.push(FailureSite {
        class: crate::FailureClass::Bounds,
        operation: "slice".into(),
        message: None,
        origin: None,
    });
    module
        .define(function, plain(), |b| {
            let entry = b.entry();
            let params = b.params(entry)?;
            let lanes = vec![params[1], params[0]];
            end(b, entry, Terminator::FailLanes { site, lanes })
        })
        .unwrap();
    let verified = module.verify().unwrap();
    assert!(verified.dump(None).contains("lanes=(%1, %0)"));
    assert_eq!(
        eval::execute(
            verified,
            function,
            &[Constant::I64(4).into(), Constant::I64(-9).into()],
            &mut [],
            eval::Limits::default(),
        )
        .outcome,
        Err(eval::EvalError::FailedLanes {
            site,
            lanes: vec![-9, 4]
        })
    );

    let mut edited = module.clone();
    edited.failure_sites.clear();
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::MissingSite(site)
    );
    let mut edited = module.clone();
    edited.functions[function.0].signature.can_fail = false;
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::UndeclaredFailure
    );
    // Both lanes must be integers.
    module.functions[function.0].signature.params[0] = Type::F64;
    body_mut(&mut module).value_types[0] = Type::F64;
    assert_eq!(
        module.verify().unwrap_err().kind,
        Problem::Type {
            value: ValueId(function, 0),
            expected: Type::I64,
            actual: Type::F64,
        }
    );
}

/// More than two lanes need a site with a hole for each, and callers that
/// reserve the longer record. The others would write past a record of four words.
#[test]
fn lanes_fill_the_holes_of_a_site_that_its_callers_have_room_for() {
    let build = |count: usize, message: String, wide: bool| {
        let mut module = Module {
            wide_failures: wide,
            ..Module::default()
        };
        let signature = Signature {
            params: vec![Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        let function = module.declare("shape", signature).unwrap();
        let site = SiteId(0);
        module.failure_sites.push(FailureSite {
            class: crate::FailureClass::Postcondition,
            operation: "result".into(),
            message: Some(message),
            origin: None,
        });
        // The builder checks the lanes, and the verifier the room for them.
        let defined = module.define(function, plain(), |b| {
            let entry = b.entry();
            let lanes = vec![b.params(entry)?[0]; count];
            end(b, entry, Terminator::FailLanes { site, lanes })
        });
        defined.map(|()| (module, function))
    };
    let holes = |count| format!("shape {}", HOLE.to_string().repeat(count));
    for count in [1, 2, 3, FAILURE_LANES] {
        let (module, function) = build(count, holes(count), true).unwrap();
        let run = eval::execute(
            module.verify().unwrap(),
            function,
            &[Constant::I64(7).into()],
            &mut [],
            eval::Limits::default(),
        );
        let lanes = vec![7; count];
        let failed = match run.outcome.unwrap_err() {
            eval::EvalError::FailedLanes { lanes, .. } => lanes,
            error => {
                assert_eq!(count, 1, "{error:?}");
                continue;
            }
        };
        assert_eq!(failed, lanes);
    }
    let problem = |count, message, wide| match build(count, message, wide) {
        Ok((module, _)) => module.verify().unwrap_err().kind,
        Err(error) => error.kind,
    };
    let site = SiteId(0);
    for count in [1, 3, FAILURE_LANES] {
        assert_eq!(
            problem(count, holes(count), false),
            Problem::WideFailure(site)
        );
    }
    let above = FAILURE_LANES + 1;
    assert_eq!(
        problem(above, holes(above), true),
        Problem::WideFailure(site)
    );
    for (count, message) in [(2, holes(3)), (4, holes(3)), (0, holes(1)), (3, holes(0))] {
        let kind = problem(count, message, true);
        assert_eq!(kind, Problem::FailureLanes(site), "{count}");
    }
}

#[test]
fn verifier_checks_memory_and_transitive_call_effects() {
    let mut module = Module::default();
    let buffer = Type::Buffer(Scalar::I64);
    let signature = Signature {
        params: vec![buffer, Type::I64, Type::I64, Type::F64],
        results: vec![],
        effects: [Effect::Host, Effect::WriteMemory].into(),
        ..Signature::default()
    };
    let external = module.declare("external_write", signature.clone()).unwrap();
    let function = module.declare("store_then_call", signature).unwrap();
    module
        .define(function, plain(), |b| {
            let start = b.entry();
            let args = b.params(start)?.to_vec();
            b.emit(start, Op::Store(args[0], args[1], args[2]), plain())?;
            b.emit(start, Op::Call(external, args), plain())?;
            end(b, start, Terminator::Return(vec![]))
        })
        .unwrap();
    module.verify().unwrap();

    let mut edited = module.clone();
    edited.functions[function.0]
        .signature
        .effects
        .remove(&Effect::Host);
    assert_eq!(
        edited.verify().unwrap_err().to_string(),
        "fn1: bb0: instruction 1: undeclared effect host"
    );

    let mut edited = module.clone();
    edited.functions[function.0]
        .signature
        .effects
        .remove(&Effect::WriteMemory);
    assert_eq!(
        edited.verify().unwrap_err().to_string(),
        "fn1: bb0: instruction 0: undeclared effect write-memory"
    );

    let mut edited = module.clone();
    edited.functions[external.0].signature.can_fail = true;
    assert_eq!(
        edited.verify().unwrap_err().kind,
        Problem::FallibleCall(external)
    );

    let block = &mut module.functions[function.0].body.as_mut().unwrap().blocks[0];
    block.instructions[0].op = Op::Store(block.params[0], block.params[1], block.params[3]);
    assert_eq!(
        module.verify().unwrap_err().to_string(),
        "fn1: bb0: instruction 0: %3: expected i64, got f64"
    );
}

#[test]
fn verifier_handles_deep_graphs_without_recursion() {
    let mut module = Module::default();
    let signature = Signature {
        params: vec![Type::I64],
        results: vec![Type::I64],
        ..Signature::default()
    };
    let function = module.declare("long_chain", signature).unwrap();
    module
        .define(function, plain(), |b| {
            let mut current = b.entry();
            let input = b.params(current)?[0];
            for _ in 0..50_000 {
                let next = b.block(&[], plain())?;
                end(b, current, Terminator::Jump(Edge::new(next, [])))?;
                current = next;
            }
            end(b, current, Terminator::Return(vec![input]))
        })
        .unwrap();
    module.verify().unwrap();
}

#[test]
fn verifier_checks_backedges_in_a_loop_with_two_entries() {
    let mut module = Module::default();
    let id = module
        .declare(
            "two_entries",
            Signature {
                params: vec![Type::BOOL],
                results: vec![Type::I64],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let start = b.entry();
            let condition = b.params(start)?[0];
            let zero = one(b, start, Op::Const(Constant::I64(0)))?;
            let left = b.block(&[], plain())?;
            let right = b.block(&[], plain())?;
            let join = b.block(&[Type::I64], plain())?;
            end(
                b,
                start,
                Terminator::Branch(condition, Edge::new(left, []), Edge::new(right, [])),
            )?;
            let left_value = one(b, left, Op::Const(Constant::I64(1)))?;
            end(
                b,
                left,
                Terminator::Branch(
                    condition,
                    Edge::new(right, []),
                    Edge::new(join, [left_value]),
                ),
            )?;
            end(
                b,
                right,
                Terminator::Branch(condition, Edge::new(left, []), Edge::new(join, [zero])),
            )?;
            end(b, join, Terminator::Return(b.params(join)?.to_vec()))
        })
        .unwrap();
    module.verify().unwrap();

    let left_value = body_mut(&mut module).blocks[1].instructions[0].results[0];
    let Terminator::Branch(_, _, exit) =
        &mut body_mut(&mut module).blocks[2].exit.as_mut().unwrap().term
    else {
        unreachable!()
    };
    exit.args[0] = left_value;
    let error = module.verify().unwrap_err();
    assert_eq!(error.location.block, Some(BlockId(id, 2)));
    assert_eq!(error.kind, Problem::DoesNotDominate(left_value));
}

#[test]
fn dump_traces_an_output_and_failed_guard_to_linked_source() {
    use crate::{SourceSpan, modules::Project};
    use std::{fs, path::Path};

    fn build(root: &Path) -> String {
        let entry = root.join("main.tes");
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let span_at = |file: &str, token: Option<&str>| {
            linked
                .source
                .lines()
                .enumerate()
                .find_map(|(index, line)| {
                    let (path, _) = linked.origin(index + 1)?;
                    if !path.ends_with(file) || !line.starts_with(' ') {
                        return None;
                    }
                    let (start, end) = match token {
                        Some(token) => {
                            let start = line.find(token)?;
                            (start, start + token.len())
                        }
                        None => (line.len() - line.trim_start().len(), line.trim_end().len()),
                    };
                    Some(SourceSpan {
                        file: None,
                        line: index + 1,
                        start,
                        end,
                    })
                })
                .unwrap()
        };
        let mut module = Module::default();
        let origin = module.add_origin(Origin::from_linked(
            &linked,
            Some(9),
            Some(span_at("arithmetic.tes", Some("+"))),
            vec![span_at("main.tes", None)],
        ));
        let site = module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::Arithmetic,
                operation: "add".into(),
                message: None,
                origin: Some(origin),
            })
            .unwrap();
        let signature = Signature {
            params: vec![Type::I64],
            results: vec![Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        let function = module.declare("main", signature).unwrap();
        let metadata = Metadata {
            origin: Some(origin),
            reason: Some("inlined direct helper".into()),
        };
        module
            .define(function, plain(), |b| {
                let start = b.entry();
                let input = b.params(start)?[0];
                let fail = b.block(&[], plain())?;
                let success = b.block(&[Type::I64], plain())?;
                let results = b.emit(start, Op::Checked(Math::Add, input, input), metadata)?;
                end(
                    b,
                    start,
                    Terminator::Branch(
                        results[1],
                        Edge::new(fail, []),
                        Edge::new(success, [results[0]]),
                    ),
                )?;
                end(b, fail, Terminator::Fail { site, lane: None })?;
                end(b, success, Terminator::Return(b.params(success)?.to_vec()))
            })
            .unwrap();
        module.verify().unwrap().dump(Some(root))
    }

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    fs::write(
        root.join("main.tes"),
        "use arithmetic (twice)\nmain(x) : Int → Int ← twice(x)\n",
    )
    .unwrap();
    fs::write(
        root.join("arithmetic.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    let dump = build(&root);
    assert_eq!(dump, build(&root));
    assert_eq!(
        dump,
        concat!(
            "origin0 graph=%9 operation=\"arithmetic.tes\":1:33..34 inlined-at=\"main.tes\":2:26..34\n",
            "site0 arithmetic \"add\" @origin0\n",
            "fn0 \"main\"(i64) -> (i64) can-fail {\n",
            "bb0(%0: i64):\n",
            "  %2: i64, %3: bool = checked.add %0, %0 @origin0 reason=\"inlined direct helper\"\n",
            "  branch %3, bb1(), bb2(%2)\n",
            "bb1():\n",
            "  fail site0\n",
            "bb2(%1: i64):\n",
            "  return (%1)\n",
            "}\n",
        )
    );
}

/// A call may rename the sites of its callee only to sites that say the same.
#[test]
fn renamed_sites_exist_and_say_the_same() {
    use crate::FailureClass::{Arithmetic, Bounds};
    // Sites 0 and 1 belong to the callee, the others to calls of it.
    let build = |edit: &dyn Fn(&mut Module), shift: SiteShift, fails: bool, lanes: usize| {
        let mut module = Module::default();
        for class in [Arithmetic, Bounds, Arithmetic, Bounds] {
            module
                .add_failure_site(FailureSite {
                    class,
                    operation: "add".into(),
                    message: Some("integer overflow".into()),
                    origin: None,
                })
                .unwrap();
        }
        let plain = Metadata::default;
        let signature = Signature {
            params: vec![Type::BOOL, Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        let callee = module.declare("callee", signature.clone()).unwrap();
        let caller = module.declare("caller", signature).unwrap();
        let fail = |site, lane: ValueId| Terminator::Fail {
            site: SiteId(site),
            lane: (lanes == 1).then_some(lane),
        };
        module
            .define(callee, plain(), |b| {
                let entry = b.entry();
                let params = b.params(entry)?.to_vec();
                let [yes, no] = [b.block(&[], plain())?, b.block(&[], plain())?];
                let edges = [yes, no].map(|to| Edge::new(to, []));
                let [first, second] = edges;
                b.terminate(entry, Terminator::Branch(params[0], first, second), plain())?;
                for (at, block) in [yes, no].into_iter().enumerate() {
                    let term = match fails {
                        true => fail(at, params[1]),
                        false => Terminator::Return(vec![]),
                    };
                    b.terminate(block, term, plain())?;
                }
                Ok(())
            })
            .unwrap();
        module
            .define(caller, plain(), |b| {
                let entry = b.entry();
                let args = b.params(entry)?.to_vec();
                let [call, own] = [b.block(&[], plain())?, b.block(&[], plain())?];
                let edges = [call, own].map(|to| Edge::new(to, []));
                let [first, second] = edges;
                b.terminate(entry, Terminator::Branch(args[0], first, second), plain())?;
                // A failure of its own at a site that the call can rename to.
                let term = Terminator::Fail {
                    site: SiteId(2),
                    lane: None,
                };
                b.terminate(own, term, plain())?;
                let done = b.block(&[], plain())?;
                let term = Terminator::TryCall {
                    callee,
                    args,
                    success: done,
                    cleanup: None,
                    sites: Some(shift),
                };
                b.terminate(call, term, plain())?;
                b.terminate(done, Terminator::Return(vec![]), plain())
            })
            .map_err(|error| error.kind)?;
        edit(&mut module);
        module.verify().map(drop).map_err(|error| error.kind)
    };
    let shift = |from, to, count| SiteShift {
        from: SiteId(from),
        to: SiteId(to),
        count,
    };
    let keep = |_: &mut Module| ();
    let good = shift(0, 2, 2);
    assert_eq!(build(&keep, good, true, 0), Ok(()));
    assert_eq!(build(&keep, shift(0, 0, 2), true, 0), Ok(()));

    // The target has to be inside the module, and the range exact.
    let outside = build(&keep, shift(0, 3, 2), true, 0);
    assert_eq!(outside, Err(Problem::MissingSite(SiteId(3))));
    for (from, count) in [(0, 1), (0, 3), (1, 1), (1, 2)] {
        let wrong = build(&keep, shift(from, 0, count), true, 0);
        assert_eq!(
            wrong,
            Err(Problem::ShiftRange(SiteId(from))),
            "{from} {count}"
        );
    }
    let empty = build(&keep, shift(0, 2, 0), true, 0);
    assert_eq!(empty, Err(Problem::MissingSite(SiteId(2))));

    // Only the origin may differ.
    let meaning = Err(Problem::ShiftMeaning(SiteId(1)));
    let edits: [(&dyn Fn(&mut Module), _); 4] = [
        (&|m| m.failure_sites[3].class = Arithmetic, meaning),
        (&|m| m.failure_sites[3].operation = "sub".into(), meaning),
        (&|m| m.failure_sites[3].message = None, meaning),
        (
            &|m| {
                let origin = m.add_origin(Origin::default());
                m.failure_sites[3].origin = Some(origin);
            },
            Ok(()),
        ),
    ];
    for (edit, expected) in edits {
        assert_eq!(build(edit, good, true, 0), expected);
    }
    // The caller fails at site 2 without a lane.
    let lanes = build(&keep, good, true, 1);
    assert_eq!(lanes, Err(Problem::ShiftMeaning(SiteId(0))));

    // A hole is part of the message, so both sites take the same lanes.
    let holes = |to: usize| {
        let mut module = Module {
            wide_failures: true,
            ..Module::default()
        };
        let signature = Signature {
            params: vec![Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        for count in [3, 3, 2, 0] {
            let message = format!("shape {}", HOLE.to_string().repeat(count));
            module.failure_sites.push(FailureSite {
                class: Bounds,
                operation: "shape".into(),
                message: Some(message),
                origin: None,
            });
        }
        let callee = module.declare("callee", signature.clone()).unwrap();
        let caller = module.declare("caller", signature).unwrap();
        let fail = |b: &mut Builder<'_>| {
            let entry = b.entry();
            let lanes = vec![b.params(entry)?[0]; 3];
            let site = SiteId(0);
            end(b, entry, Terminator::FailLanes { site, lanes })
        };
        module.define(callee, plain(), fail).unwrap();
        let call = |b: &mut Builder<'_>| {
            let entry = b.entry();
            let success = b.block(&[], plain())?;
            let term = Terminator::TryCall {
                callee,
                args: b.params(entry)?.to_vec(),
                success,
                cleanup: None,
                sites: Some(shift(0, to, 1)),
            };
            end(b, entry, term)?;
            end(b, success, Terminator::Return(vec![]))
        };
        module.define(caller, plain(), call).unwrap();
        let verified = module.verify().map_err(|error| error.kind)?;
        let args = [Constant::I64(7).into()];
        let run = eval::execute(verified, caller, &args, &mut [], Default::default());
        let failed = eval::EvalError::FailedLanes {
            site: SiteId(to),
            lanes: vec![7; 3],
        };
        assert_eq!(run.outcome, Err(failed));
        // The room for the lanes is a rule of the whole module.
        module.wide_failures = false;
        let narrow = module.verify().unwrap_err().kind;
        assert_eq!(narrow, Problem::WideFailure(SiteId(0)));
        Ok(())
    };
    assert_eq!(holes(1), Ok(()));
    for to in [2, 3] {
        assert_eq!(holes(to), Err(Problem::ShiftMeaning(SiteId(0))));
    }

    // A call keeps a common site, and cannot rename another one to it.
    let common = |m: &mut Module| m.common_sites = 1;
    let range = Err(Problem::ShiftRange(SiteId(0)));
    assert_eq!(build(&common, good, true, 0), range);
    assert_eq!(build(&common, shift(1, 3, 1), true, 0), Ok(()));
    let to_common = build(&common, shift(1, 0, 1), true, 0);
    assert_eq!(to_common, range);

    // Nothing to rename.
    assert_eq!(build(&keep, good, false, 0), range);
    let infallible = |m: &mut Module| m.functions[0].signature.can_fail = false;
    assert_eq!(build(&infallible, good, false, 0), range);
}

/// Three functions, each of which calls the one before it. The first fails at
/// `fails`, and the others have a shift or none. `kinds` counts the module's own
/// sites, the named ones and the others. All say the same.
fn chain(kinds: [usize; 3], fails: &[usize], shifts: [Option<SiteShift>; 2]) -> Module {
    let mut module = Module {
        common_sites: kinds[0] + kinds[1],
        named_sites: kinds[1],
        ..Module::default()
    };
    for at in 0..kinds.iter().sum() {
        // The place tells the sites apart.
        let origin = module.add_origin(Origin {
            graph_slot: Some(at),
            ..Origin::default()
        });
        module.failure_sites.push(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "add".into(),
            message: None,
            origin: Some(origin),
        });
    }
    let signature = Signature {
        params: vec![Type::BOOL],
        can_fail: true,
        ..Signature::default()
    };
    let names = ["inner", "middle", "outer"];
    let ids = names.map(|name| module.declare(name, signature.clone()).unwrap());
    let inner = |b: &mut Builder<'_>| {
        // Each of the first ones is behind a branch, the last one is certain.
        let (mut at, (last, rest)) = (b.entry(), fails.split_last().unwrap());
        let which = b.params(at)?[0];
        let fail = |site| Terminator::Fail {
            site: SiteId(site),
            lane: None,
        };
        for &site in rest {
            let [bad, next] = [b.block(&[], plain())?, b.block(&[], plain())?];
            let branch = Terminator::Branch(which, Edge::new(bad, []), Edge::new(next, []));
            end(b, at, branch)?;
            end(b, bad, fail(site))?;
            at = next;
        }
        end(b, at, fail(*last))
    };
    module.define(ids[0], plain(), inner).unwrap();
    for (at, sites) in shifts.into_iter().enumerate() {
        let call = |b: &mut Builder<'_>| {
            let entry = b.entry();
            let success = b.block(&[], plain())?;
            let term = Terminator::TryCall {
                callee: ids[at],
                args: b.params(entry)?.to_vec(),
                success,
                cleanup: None,
                sites,
            };
            end(b, entry, term)?;
            end(b, success, Terminator::Return(vec![]))
        };
        module.define(ids[at + 1], plain(), call).unwrap();
    }
    module
}

fn rename(from: usize, to: usize, count: usize) -> Option<SiteShift> {
    Some(SiteShift {
        from: SiteId(from),
        to: SiteId(to),
        count,
    })
}

/// The place that a call of the last function fails at.
fn failed_at(module: &Module, first: bool) -> usize {
    let outer = FunctionId(
        module
            .functions
            .iter()
            .rposition(|f| f.name.starts_with("outer"))
            .unwrap(),
    );
    let args = [Constant::Bool(first).into()];
    let run = eval::execute(
        module.verify().unwrap(),
        outer,
        &args,
        &mut [],
        Default::default(),
    );
    let Err(eval::EvalError::Failed { site, .. }) = run.outcome else {
        panic!("{:?}", run.outcome);
    };
    let origin = module.failure_sites[site.0].origin.unwrap();
    module.origins[origin.0].graph_slot.unwrap()
}

/// Sites 0 and 1 belong to the module, 2 to 4 are named, 5 to 9 are the others.
/// The callee fails at 5 and 6.
#[test]
fn a_call_can_rename_to_named_sites() {
    let kinds = [2, 3, 5];
    let verify = |shifts| {
        let verified = chain(kinds, &[5, 6], shifts).verify().map(drop);
        verified.map_err(|error| error.kind)
    };
    let range = |site| Err(Problem::ShiftRange(SiteId(site)));
    // Wholly in one of the two kinds that a call can rename to.
    for to in [2, 3, 5, 7, 8] {
        assert_eq!(verify([rename(5, to, 2), None]), Ok(()), "{to}");
    }
    // The module's own sites, and the edges between the kinds.
    for to in [0, 1, 4] {
        assert_eq!(verify([rename(5, to, 2), None]), range(to), "{to}");
    }

    // The middle one returns nothing after it has renamed to named sites, so
    // nobody can rename them again.
    for (from, count) in [(2, 2), (5, 2), (7, 2)] {
        assert_eq!(
            verify([rename(5, 2, 2), rename(from, 7, count)]),
            range(from)
        );
    }
    // It returns what it renames to one of the others.
    assert_eq!(verify([rename(5, 7, 2), rename(7, 2, 2)]), Ok(()));
    assert_eq!(verify([rename(5, 7, 2), rename(5, 2, 2)]), range(5));

    // Which place a failure names.
    for (shifts, places) in [
        ([None, None], [5, 6]),
        ([rename(5, 2, 2), None], [2, 3]),
        ([rename(5, 7, 2), None], [7, 8]),
        ([rename(5, 7, 2), rename(7, 3, 2)], [3, 4]),
        ([None, rename(5, 3, 2)], [3, 4]),
    ] {
        let module = chain(kinds, &[5, 6], shifts);
        let found = [true, false].map(|first| failed_at(&module, first));
        assert_eq!(found, places, "{shifts:?}");
        // The same after a branch and its site are gone.
        let mut module = module;
        branches::simplify(&mut module);
        let found = [true, false].map(|first| failed_at(&module, first));
        assert_eq!(found, places, "{shifts:?}");
    }

    // What a callee fails at itself may be named as well, and stays.
    let module = chain(kinds, &[3, 6], [rename(6, 2, 1), None]);
    assert_eq!([true, false].map(|first| failed_at(&module, first)), [3, 2]);
    let refused = chain(kinds, &[3, 6], [rename(3, 7, 2), None]);
    assert_eq!(
        refused.verify().unwrap_err().kind,
        Problem::ShiftRange(SiteId(3))
    );
}

/// Calls are fitted to the sites that are left when a branch is gone, by the
/// same rule as the verifier's.
#[test]
fn a_fitted_call_returns_no_named_site() {
    // The middle one fails at site 7 itself after its call, and returns only that.
    let after = |module: &mut Module| {
        let body = module.functions[1].body.as_mut().unwrap();
        body.blocks[1].exit.as_mut().unwrap().term = Terminator::Fail {
            site: SiteId(7),
            lane: None,
        };
    };
    let shifts = [rename(5, 2, 2), rename(7, 9, 1)];
    let mut module = chain([2, 3, 5], &[5, 6], shifts);
    after(&mut module);
    module.verify().unwrap();
    // The first failure of the inner one can no longer happen.
    let body = module.functions[0].body.as_mut().unwrap();
    let no = ValueId(FunctionId(0), body.value_types.len());
    body.value_types.push(Type::BOOL);
    body.blocks[0].instructions.push(Instruction {
        results: vec![no],
        op: Op::Const(Constant::Bool(false)),
        metadata: plain(),
    });
    let Terminator::Branch(which, ..) = &mut body.blocks[0].exit.as_mut().unwrap().term else {
        panic!("a branch");
    };
    *which = no;
    branches::simplify(&mut module);
    module.verify().unwrap();
    let shifts = module.functions[1..].iter().flat_map(|function| {
        let blocks = &function.body.as_ref().unwrap().blocks;
        blocks
            .iter()
            .filter_map(|block| match block.exit.as_ref().unwrap().term {
                Terminator::TryCall { sites, .. } => Some(sites),
                _ => None,
            })
    });
    assert_eq!(
        shifts.collect::<Vec<_>>(),
        [rename(6, 3, 1), rename(7, 9, 1)]
    );
    assert_eq!([true, false].map(|first| failed_at(&module, first)), [3, 3]);
}

/// The other checks hold for named sites too.
#[test]
fn a_named_site_says_the_same() {
    let kinds = [1, 2, 2];
    let verify = |edit: &dyn Fn(&mut Module)| {
        let mut module = chain(kinds, &[3, 4], [rename(3, 1, 2), None]);
        edit(&mut module);
        module.verify().map(drop).map_err(|error| error.kind)
    };
    assert_eq!(verify(&|_| ()), Ok(()));
    let meaning = Err(Problem::ShiftMeaning(SiteId(4)));
    assert_eq!(
        verify(&|m| m.failure_sites[2].operation = "sub".into()),
        meaning
    );
    assert_eq!(
        verify(&|m| m.failure_sites[2].message = Some("no".into())),
        meaning
    );
    assert_eq!(
        verify(&|m| m.failure_sites[2].class = crate::FailureClass::Bounds),
        meaning
    );
    // Another function fails there with a lane.
    let lane = |m: &mut Module| {
        let signature = Signature {
            params: vec![Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        let other = m.declare("other", signature).unwrap();
        let fail = |b: &mut Builder<'_>| {
            let entry = b.entry();
            let lane = Some(b.params(entry)?[0]);
            end(
                b,
                entry,
                Terminator::Fail {
                    site: SiteId(2),
                    lane,
                },
            )
        };
        m.define(other, plain(), fail).unwrap();
    };
    assert_eq!(verify(&lane), meaning);
    // The kinds have to be parts of all sites.
    let parts = Err(Problem::Internal(
        "the common sites are not a part of all sites",
    ));
    assert_eq!(verify(&|m| m.named_sites = 4), parts);
    assert_eq!(verify(&|m| m.common_sites = 6), parts);
}

/// The kinds of two modules stay apart, and every call keeps its places.
#[test]
fn joined_modules_keep_three_kinds_of_sites() {
    use join::join;
    let kinds: [[usize; 3]; 5] = [[2, 3, 5], [1, 2, 4], [0, 2, 4], [2, 0, 4], [0, 0, 4]];
    let modules = kinds.map(|kinds @ [own, named, _]| {
        let first = own + named;
        let to = if named == 0 { first + 2 } else { own };
        // One failure is common if there is such a site, the other is renamed.
        let fails = [first.saturating_sub(1), first + 1];
        let from = if first == 0 { 0 } else { first + 1 };
        let count = first + 2 - from;
        let shifts = [rename(from, to, count), None];
        (chain(kinds, &fails, shifts), kinds)
    });
    for (one, a) in &modules {
        for (other, b) in &modules {
            let mut joined = one.clone();
            // Tell the origins of the second apart.
            let mut second = other.clone();
            for origin in &mut second.origins {
                origin.graph_slot = origin.graph_slot.map(|at| at + 100);
            }
            let moved = join(
                (&mut joined, &mut Default::default()),
                (second, Default::default()),
            )
            .unwrap();
            assert_eq!(joined.own_sites(), a[0] + b[0]);
            assert_eq!(joined.named_sites, a[1] + b[1]);
            // In each kind those of the first module, then those of the second.
            let slots = joined
                .failure_sites
                .iter()
                .map(|site| joined.origins[site.origin.unwrap().0].graph_slot.unwrap());
            let part = |kind: usize, kinds: &[usize; 3], add: usize| {
                let start: usize = kinds[..kind].iter().sum();
                (start + add..start + add + kinds[kind]).collect::<Vec<_>>()
            };
            let expected: Vec<_> = (0..3)
                .flat_map(|kind| [part(kind, a, 0), part(kind, b, 100)])
                .flatten()
                .collect();
            assert_eq!(slots.collect::<Vec<_>>(), expected, "{a:?} {b:?}");
            for first in [true, false] {
                assert_eq!(failed_at(&joined, first), failed_at(other, first) + 100);
                // The functions of the first module come first.
                let mut own = joined.clone();
                own.functions.truncate(moved[0].0);
                assert_eq!(failed_at(&own, first), failed_at(one, first));
            }
        }
    }
}

/// The dump names a shared body, and at a call of it which sites it renames
/// and which blocks release what the caller owns.
#[test]
fn dumps_show_shared_calls() {
    let mut module = Module::default();
    for _ in 0..2 {
        module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::Arithmetic,
                operation: "add".into(),
                message: Some("integer overflow".into()),
                origin: None,
            })
            .unwrap();
    }
    let signature = Signature {
        params: vec![Type::I64],
        results: vec![Type::I64],
        can_fail: true,
        ..Signature::default()
    };
    let body = module.declare("shared body", signature.clone()).unwrap();
    let main = module.declare("main", signature).unwrap();
    module
        .define(body, plain(), |b| {
            let entry = b.entry();
            let x = b.params(entry)?[0];
            let [value, failed] = b.emit(entry, Op::Checked(Math::Add, x, x), plain())?[..] else {
                unreachable!()
            };
            let bad = b.block(&[], plain())?;
            let good = b.block(&[], plain())?;
            let branch = Terminator::Branch(failed, Edge::new(bad, []), Edge::new(good, []));
            end(b, entry, branch)?;
            let site = SiteId(0);
            end(b, bad, Terminator::Fail { site, lane: None })?;
            end(b, good, Terminator::Return(vec![value]))
        })
        .unwrap();
    module
        .define(main, plain(), |b| {
            let entry = b.entry();
            let args = b.params(entry)?.to_vec();
            let done = b.block(&[Type::I64], plain())?;
            let release = b.block(&[], plain())?;
            let call = Terminator::TryCall {
                callee: body,
                args,
                success: done,
                cleanup: Some(Edge::new(release, [])),
                sites: Some(SiteShift {
                    from: SiteId(0),
                    to: SiteId(1),
                    count: 1,
                }),
            };
            end(b, entry, call)?;
            end(b, release, Terminator::Resume)?;
            end(b, done, Terminator::Return(b.params(done)?.to_vec()))
        })
        .unwrap();
    let dump = module.verify().unwrap().dump(None);
    for line in [
        "fn0 \"shared body\"(i64) -> (i64) can-fail {",
        "  try.call fn0(%0) then bb1 else rename site0+1 to site1, cleanup bb2()",
        "  resume",
        "fn1 \"main\"(i64) -> (i64) can-fail {",
    ] {
        assert!(dump.lines().any(|one| one == line), "{line}\n{dump}");
    }
}

/// The structure of a call that can fail, one mistake at a time.
#[test]
fn every_rule_for_a_checked_call_is_enforced() {
    let effect = Effect::Host;
    let build = |edit: &dyn Fn(&mut Module)| {
        let mut module = Module::default();
        let signature = Signature {
            params: vec![Type::I64, Type::BOOL],
            results: vec![Type::I64, Type::BOOL],
            effects: [effect].into(),
            can_fail: true,
        };
        let callee = module.declare("callee", signature.clone()).unwrap();
        let caller = module.declare("caller", signature.clone()).unwrap();
        module.declare("external", signature).unwrap();
        module
            .define(callee, plain(), |b| {
                let entry = b.entry();
                end(b, entry, Terminator::Return(b.params(entry)?.to_vec()))
            })
            .unwrap();
        module
            .define(caller, plain(), |b| {
                let entry = b.entry();
                let success = b.block(&[Type::I64, Type::BOOL], plain())?;
                let term = Terminator::TryCall {
                    callee,
                    args: b.params(entry)?.to_vec(),
                    success,
                    cleanup: None,
                    sites: None,
                };
                end(b, entry, term)?;
                end(b, success, Terminator::Return(b.params(success)?.to_vec()))
            })
            .unwrap();
        edit(&mut module);
        module.verify().map(drop).map_err(|error| error.kind)
    };
    assert_eq!(build(&|_| ()), Ok(()));

    let [callee, caller, external] = [0, 1, 2].map(FunctionId);
    let value = |at| ValueId(caller, at);
    let call = |edit: &dyn Fn(&mut FunctionId, &mut Vec<ValueId>, &mut BlockId)| {
        build(&|module| {
            let body = module.functions[caller.0].body.as_mut().unwrap();
            let Terminator::TryCall {
                callee,
                args,
                success,
                ..
            } = &mut body.blocks[0].exit.as_mut().unwrap().term
            else {
                unreachable!()
            };
            edit(callee, args, success);
        })
    };
    let arity = |role, actual| {
        Err(Problem::Arity {
            role,
            expected: 2,
            actual,
        })
    };
    let wrong = |at, expected, actual| {
        Err(Problem::Type {
            value: value(at),
            expected,
            actual,
        })
    };

    // Arguments.
    let missing = call(&|_, args, _| args.truncate(1));
    assert_eq!(missing, arity("call arguments", 1));
    let extra = call(&|_, args, _| args.push(value(0)));
    assert_eq!(extra, arity("call arguments", 3));
    let swapped = call(&|_, args, _| args.swap(0, 1));
    assert_eq!(swapped, wrong(1, Type::I64, Type::BOOL));
    // A result of the call does not exist before it.
    let early = call(&|_, args, _| args[0] = value(2));
    assert_eq!(early, Err(Problem::DoesNotDominate(value(2))));

    // Results.
    let results = |edit: &dyn Fn(&mut Vec<Type>)| {
        build(&|module| {
            let body = &mut module.functions[callee.0];
            edit(&mut body.signature.results);
            // The body returns what its signature says.
            let count = body.signature.results.len();
            let exit = body.body.as_mut().unwrap().blocks[0].exit.as_mut();
            let term = &mut exit.unwrap().term;
            let first = ValueId(callee, 0);
            *term = Terminator::Return(vec![first; count]);
        })
    };
    let fewer = results(&|all| all.truncate(1));
    let role = "call success parameters";
    assert_eq!(
        fewer,
        Err(Problem::Arity {
            role,
            expected: 1,
            actual: 2
        })
    );
    let other = results(&|all| all[1] = Type::I64);
    assert_eq!(other, wrong(3, Type::I64, Type::BOOL));

    // The block after the call.
    let absent = BlockId(caller, 7);
    let target = |to| call(&|_, _, success| *success = to);
    assert_eq!(target(absent), Err(Problem::MissingBlock(absent)));
    let elsewhere = BlockId(callee, 0);
    assert_eq!(target(elsewhere), Err(Problem::MissingBlock(elsewhere)));
    assert_eq!(target(BlockId(caller, 0)), Err(Problem::EntryPredecessor));

    // The function.
    let unknown = FunctionId(9);
    let calls = |to| call(&|callee, _, _| *callee = to);
    assert_eq!(calls(unknown), Err(Problem::MissingFunction(unknown)));
    assert_eq!(calls(external), Err(Problem::ExternalTryCall(external)));
    assert_eq!(calls(caller), Err(Problem::RecursiveCall));

    // What the signature of the caller has to admit.
    let silent = build(&|m| m.functions[caller.0].signature.can_fail = false);
    assert_eq!(silent, Err(Problem::UndeclaredFailure));
    let pure = build(&|m| m.functions[caller.0].signature.effects.clear());
    assert_eq!(pure, Err(Problem::UndeclaredEffect(effect)));
    // An ordinary call has no edge for the failure.
    let plainly = build(&|module| {
        let body = module.functions[caller.0].body.as_mut().unwrap();
        let args = body.blocks[0].params.clone();
        let results = std::mem::take(&mut body.blocks[1].params);
        body.blocks[0].instructions.push(Instruction {
            op: Op::Call(callee, args),
            results,
            metadata: plain(),
        });
        let next = Edge::new(BlockId(caller, 1), []);
        body.blocks[0].exit.as_mut().unwrap().term = Terminator::Jump(next);
    });
    assert_eq!(plainly, Err(Problem::FallibleCall(callee)));
}
