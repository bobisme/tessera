use super::*;
use crate::native_ssa::{Constant, Verified, eval};

#[derive(Debug, PartialEq, Eq)]
enum Value {
    Scalar(Constant),
    Dense(Vec<Constant>),
}

fn evaluate(
    module: Verified<'_>,
    call: &Invocation,
    inputs: &[&Value],
    failures: &mut Vec<(ssa::SiteId, Option<i64>)>,
) -> Result<KernelReply<Value>, ExecutionFailure> {
    let mut memory = vec![];
    let mut args = Vec::new();
    for input in inputs {
        match input {
            Value::Scalar(value) => args.push((*value).into()),
            Value::Dense(cells) => {
                args.push(eval::Value::Buffer(memory.len()));
                memory.push(eval::Buffer {
                    element: call.element,
                    cells: cells.clone(),
                });
            }
        }
    }
    if let Some(n) = call.capacity {
        let zero = match call.element {
            ssa::Scalar::I64 => Constant::I64(0),
            ssa::Scalar::F32 => Constant::F32(0),
            ssa::Scalar::F64 => Constant::F64(0),
            ssa::Scalar::Bool => unreachable!(),
        };
        args.push(eval::Value::Buffer(memory.len()));
        memory.push(eval::Buffer {
            element: call.element,
            cells: vec![zero; n],
        });
    }
    args.extend(call.scalars.iter().copied().map(eval::Value::from));
    let limits = eval::Limits {
        steps: 100_000,
        memory_cells: 4096,
    };
    let run = eval::execute(module, call.function, &args, &mut memory, limits);
    Ok(match run.outcome {
        Err(eval::EvalError::Failed { site, lane }) => {
            failures.push((site, lane));
            KernelReply::Failed { site, lane }
        }
        Err(error) => panic!("unexpected private ABI oracle error: {error:?}"),
        Ok(result) => {
            if call.capacity.is_some() {
                let mut data = memory.pop().unwrap().cells;
                let written = match result.as_slice() {
                    [] => None,
                    [eval::Value::Scalar(Constant::I64(n))] => Some(usize::try_from(*n).unwrap()),
                    _ => panic!("unexpected array reply {result:?}"),
                };
                if let Some(n) = written {
                    data.truncate(n);
                }
                KernelReply::Success {
                    value: Value::Dense(data),
                    written,
                }
            } else {
                let [eval::Value::Scalar(value)] = result.as_slice() else {
                    panic!("expected scalar, got {result:?}");
                };
                KernelReply::Success {
                    value: Value::Scalar(*value),
                    written: None,
                }
            }
        }
    })
}

fn run(
    entry: &NativeArray<'_>,
    xs: &[Constant],
    dims: &str,
    failures: &mut Vec<(ssa::SiteId, Option<i64>)>,
) -> Result<(Value, Vec<usize>), ExecutionFailure> {
    entry.bind_flat(xs.len(), dims)?.run(
        |_, input, _| {
            let cells = &xs[input.elements.clone()];
            Ok(if input.shape.is_empty() {
                Value::Scalar(cells[0])
            } else {
                Value::Dense(cells.to_vec())
            })
        },
        |module, call, inputs| evaluate(module, call, inputs, failures),
    )
}

fn ranked<T: Element>(
    source: &str,
    xs: &[T],
    dims: &str,
    encode: impl Fn(T) -> Constant + Copy,
) -> (
    Result<(Value, Vec<usize>), ExecutionFailure>,
    Vec<Option<i64>>,
) {
    let program = Program::parse(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let plan = program.arrays.as_ref().expect("typed array entry");
    let crate::products::Layout::Leaf(result) = plan.result_layout else {
        unreachable!()
    };
    let entry = program.native_array(None).unwrap();
    let mut sites = vec![];
    let got = run(
        &entry,
        &xs.iter().copied().map(encode).collect::<Vec<_>>(),
        dims,
        &mut sites,
    );
    let expected = plan
        .execute_slots(xs, dims, false, false, &mut ())
        .map(|(slots, _)| {
            let tensor = &slots[result];
            let shape = tensor.shape.clone();
            let values = if shape.is_empty() {
                Value::Scalar(encode(tensor.values().next().unwrap()))
            } else {
                Value::Dense(tensor.values().map(encode).collect())
            };
            (values, shape)
        });
    assert_eq!(got, expected, "{source}\nargs: {dims}");
    (got, sites.into_iter().map(|(_, lane)| lane).collect())
}

#[test]
fn ranked_dot_squares_and_scalar_broadcast_match_unfused_reference() {
    use Constant::I64 as I;
    let dot = "f : Vec Int n × Vec Int n → Int\nf(x,y) ← sum (x * y)\n";
    for (input, dims, want) in [
        (vec![], "n=0", 0),
        (vec![7, -3], "", -21),
        (vec![1, 2, 3, 5, 7, 11], "n=3", 52),
    ] {
        assert_eq!(
            ranked(dot, &input, dims, I).0,
            Ok((Value::Scalar(I(want)), vec![]))
        );
    }
    let squares = "energy : Matrix Int 1 n → Int\nenergy(x) ← sum (x²)\n";
    assert_eq!(
        ranked(squares, &[3, 4], "n=2", I).0,
        Ok((Value::Scalar(I(25)), vec![]))
    );

    let composite =
        "f : Matrix Int m n × Vec Int n × Int → Matrix Int m n\nf(x,y,k) ← (x + y) * k\n";
    let args = [1, 2, 3, 4, 5, 6, 11, 13, 17, 2];
    assert_eq!(
        ranked(composite, &args, "m=2,n=3", I).0,
        Ok((
            Value::Dense([24, 30, 40, 30, 36, 46].map(I).into()),
            vec![2, 3]
        )),
    );
    assert_eq!(
        ranked(composite, &[1, 2, 3, 9], "m=0,n=3", I).0,
        Ok((Value::Dense(vec![]), vec![0, 3]))
    );
    let length = "f : Vec Real n → Real\nf(x) ← length x\n";
    assert_eq!(
        ranked(length, &[1.0, 2.0], "n=2", |x: f64| Constant::F64(
            x.to_bits()
        ))
        .0,
        Ok((Value::Scalar(Constant::F64(2.0_f64.to_bits())), vec![]))
    );
    let length = "f : Vec F32 n → F32\nf(x) ← length x\n";
    assert_eq!(
        ranked(length, &[1.0, 2.0], "n=2", |x: f32| Constant::F32(
            x.to_bits()
        ))
        .0,
        Ok((Value::Scalar(Constant::F32(2.0_f32.to_bits())), vec![]))
    );
}

#[test]
fn ranked_binary_diagnostics_keep_step_then_lane_order() {
    use Constant::I64 as I;
    let source = "f : Vec Int n × Int → Int\nf(x,k) ← sum (x + k)\n";
    let (got, lanes) = ranked(source, &[i64::MAX - 1, 5, i64::MAX, 1], "n=3", I);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("add"));
    assert_eq!(lanes, [Some(2)]);
    let (got, lanes) = ranked(source, &[i64::MAX - 1, 5, 1], "n=2", I);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sum"));
    assert_eq!(lanes, [Some(1)]);

    let source =
        "f : Vec Int n × Vec Int m → Int\nf(x,y) ←\n  squared ← x * x\n  sum (squared + y)\n";
    let (got, lanes) = ranked(source, &[1, i64::MAX, 2, 3, 4], "n=2,m=3", I);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("multiply"));
    assert_eq!(lanes, [Some(1)]);
    let (got, lanes) = ranked(source, &[1, 2, 2, 3, 4], "n=2,m=3", I);
    assert_eq!(got.unwrap_err().class, FailureClass::Bounds);
    assert!(lanes.is_empty());
}

#[test]
fn float_reductions_preserve_order_precision_and_checked_failure() {
    let source = "f : Vec F64 n → F64\nf(x) ← sum x\n";
    let encode = |x: f64| Constant::F64(x.to_bits());
    let dot = "dot : Vec F64 n × Vec F64 n → F64\ndot(a,b) ← sum (a × b)\n";
    assert_eq!(
        ranked(dot, &[1.5, 2.0, -3.0, 4.0], "n=2", encode).0,
        Ok((Value::Scalar(encode(3.5)), vec![]))
    );
    for (input, expected) in [
        (vec![1e16, 1.0, -1e16], 0.0),
        (vec![1e16, -1e16, 1.0], 1.0),
        (vec![-0.0], 0.0),
    ] {
        assert_eq!(
            ranked(source, &input, "", encode).0,
            Ok((Value::Scalar(encode(expected)), vec![]))
        );
    }
    let (got, lanes) = ranked(source, &[f64::MAX, f64::MAX, -f64::MAX], "", encode);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sum"));
    assert_eq!(lanes, [Some(1)]);
    let (got, lanes) = ranked(
        "f : Vec F32 n → F32\nf(x) ← sum (x²)\n",
        &[1.0, f32::MAX],
        "",
        |x: f32| Constant::F32(x.to_bits()),
    );
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("multiply"));
    assert_eq!(lanes, [Some(1)]);
}

#[test]
fn vector_filter_compacts_and_reduces_in_filtered_logical_order() {
    use Constant::I64 as I;
    let filter = Program::parse("f(xs) ← xs → positive\n").unwrap();
    let plan = filter.native_array(None).unwrap();
    assert_eq!(
        run(&plan, &[-3, 7, 0, 1, -1].map(I), "", &mut vec![]),
        Ok((Value::Dense(vec![I(7), I(1)]), vec![2]))
    );
    assert_eq!(
        run(&plan, &[-3, 0].map(I), "", &mut vec![]),
        Ok((Value::Dense(vec![]), vec![0]))
    );
    let filtered = Program::parse("f(xs) ← xs → positive → sum\n").unwrap();
    let plan = filtered.native_array(None).unwrap();
    let ints = [-3, i64::MAX, -4, 1];
    let mut failures = vec![];
    let actual = run(&plan, &ints.map(I), "", &mut failures).unwrap_err();
    let expected = filtered
        .graph
        .run_with_failure(ints.into(), false, ToString::to_string)
        .err()
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        failures.iter().map(|(_, lane)| *lane).collect::<Vec<_>>(),
        [Some(1)]
    );
    let counts = Program::parse("f(xs) ← xs → positive → length\n").unwrap();
    assert_eq!(
        run(
            &counts.native_array(None).unwrap(),
            &ints.map(I),
            "",
            &mut vec![]
        ),
        Ok((Value::Scalar(I(2)), vec![]))
    );
}

#[test]
fn bad_private_capacity_is_rejected_before_any_store() {
    use Constant::I64 as I;
    let program =
        Program::parse("f : Vec Int n × Vec Int n → Vec Int n\nf(x, y) ← x + y\n").unwrap();
    let entry = program.native_array(None).unwrap();
    let module = entry.verified().unwrap();
    let StepAction::Run(stage) = entry.steps.last().unwrap() else {
        unreachable!()
    };
    let mut buffers = [
        eval::Buffer {
            element: ssa::Scalar::I64,
            cells: vec![I(1), I(2)],
        },
        eval::Buffer {
            element: ssa::Scalar::I64,
            cells: vec![I(3), I(4)],
        },
        eval::Buffer {
            element: ssa::Scalar::I64,
            cells: vec![I(99)],
        },
    ];
    let mut args: Vec<_> = (0..3).map(eval::Value::Buffer).collect();
    args.extend([2, 2, 2, 2, 1, 1].map(|n| eval::Value::from(I(n))));
    let run = eval::execute(
        module,
        stage.function,
        &args,
        &mut buffers,
        eval::Limits::default(),
    );
    assert_eq!(
        run.outcome,
        Err(eval::EvalError::Failed {
            site: stage.sites.bounds.unwrap(),
            lane: None
        })
    );
    assert_eq!(buffers[2].cells, [I(99)]);
}

#[test]
fn shaped_invocation_uses_the_logical_slice_of_each_backing() {
    use Constant::I64 as I;
    let program =
        Program::parse("f : Vec Int n × Vec Int n → Int\nf(x,y) ← sum (x * y)\n").unwrap();
    let entry = program.native_array(None).unwrap();
    let views = [
        DenseInput {
            shape: &[2],
            strides: &[1],
            offset: 1,
            backing_len: 3,
        },
        DenseInput {
            shape: &[2],
            strides: &[1],
            offset: 2,
            backing_len: 5,
        },
    ];
    let data: [&[i64]; 2] = [&[99, 2, 3], &[99, 99, 4, 5, 99]];
    let bound = entry.bind_shaped(&views).unwrap();
    let got = bound.run(
        |index, layout, _| {
            Ok(Value::Dense(
                data[index][layout.elements.clone()]
                    .iter()
                    .copied()
                    .map(I)
                    .collect(),
            ))
        },
        |module, call, inputs| evaluate(module, call, inputs, &mut vec![]),
    );
    assert_eq!(got, Ok((Value::Scalar(I(23)), vec![])));
}

#[test]
fn linked_ranked_failure_keeps_both_authored_spans() {
    use crate::modules::Project;
    use Constant::I64 as I;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let main = root.join("main.tes");
    let helper = root.join("helper.tes");
    fs::write(
        &helper,
        "pub square(x) : Matrix Int m n → Matrix Int m n ← x²\n",
    )
    .unwrap();
    fs::write(
        &main,
        "use helper (square)\nmain(x) : Matrix Int m n → Int ← sum(square(x))\n",
    )
    .unwrap();
    let linked = Project::load(&main).unwrap().link().unwrap();
    let program = linked.composite_program().unwrap();
    let mut sites = vec![];
    let xs = [3, i64::MAX];
    let got = run(
        &program.native_array(Some(&linked)).unwrap(),
        &xs.map(I),
        "m=1,n=2",
        &mut sites,
    )
    .unwrap_err();
    let expected = linked.execution_failure(
        program
            .arrays
            .as_ref()
            .unwrap()
            .evaluate_checked(&xs, "m=1,n=2", false, false)
            .unwrap_err(),
    );
    assert_eq!(got, expected);
    assert_eq!(got.declaration.unwrap().file, Some(helper));
    assert_eq!(got.call.unwrap().file, Some(main));
    assert_eq!(sites[0].1, Some(1));
}
