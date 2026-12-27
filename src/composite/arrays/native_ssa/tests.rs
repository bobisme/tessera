use super::*;
use crate::composite::beyond::testing::{limited, stopped};
use crate::native_ssa::{Constant, Verified, eval};

mod reverse;
mod shared;
mod trial_replay;
mod vector;

#[test]
fn array_launcher_rejects_utf8_storage() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("entry.tes");
    std::fs::write(&file, "f(xs) : Matrix Int 1 n → Int ← sum(xs)\n").unwrap();
    let linked = crate::modules::Project::load(&file)
        .unwrap()
        .link()
        .unwrap();
    let program = linked.composite_program().unwrap();
    let mut native = program.native_array(Some(&linked)).unwrap();
    // The typed array frontend only makes numeric kernels. Even if an
    // unsupported element reaches metadata encoding, it must not get a tag.
    native.element = ssa::Scalar::Utf8;
    let Err(error) = native.launcher(&linked, &[]) else {
        panic!("UTF-8 cannot enter the array launcher");
    };
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
    assert_eq!(error.operation.as_deref(), Some("launcher"));
}

#[derive(Debug, PartialEq, Eq)]
enum Value {
    Scalar(Constant),
    Dense(Vec<Constant>),
}

fn slice_value(
    value: &Value,
    shape: &[usize],
    axis: usize,
    start: usize,
    end: usize,
) -> Result<Value, ExecutionFailure> {
    let Value::Dense(values) = value else {
        unreachable!("slice requires dense input")
    };
    let layout = view_ops::slice_layout(shape, axis, start, end).unwrap();
    let mut out = Vec::with_capacity(layout.len());
    for outer in 0..layout.leading {
        let offset = (outer * layout.axis_extent + start) * layout.inner;
        out.extend_from_slice(&values[offset..offset + layout.selected * layout.inner]);
    }
    Ok(Value::Dense(out))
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
    let zero = match call.element {
        ssa::Scalar::I64 => Constant::I64(0),
        ssa::Scalar::F32 => Constant::F32(0),
        ssa::Scalar::F64 => Constant::F64(0),
        ssa::Scalar::Bool | ssa::Scalar::Utf8 | ssa::Scalar::Rows | ssa::Scalar::Byte => {
            unreachable!()
        }
    };
    let private = memory.len();
    for shape in &call.buffers {
        args.push(eval::Value::Buffer(memory.len()));
        memory.push(eval::Buffer {
            element: call.element,
            cells: vec![zero; shape.iter().product()],
        });
    }
    if let Some(n) = call.capacity {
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
        Ok(_) if !call.buffers.is_empty() => KernelReply::Buffers(
            memory
                .drain(private..)
                .zip(&call.buffers)
                .map(|(buffer, shape)| match shape.as_slice() {
                    [] => Value::Scalar(buffer.cells[0]),
                    _ => Value::Dense(buffer.cells),
                })
                .collect(),
        ),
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
        slice_value,
        |module, call, inputs| evaluate(module, call, inputs, failures),
    )
}

/// What a build reports for a result of the evaluator on words.
fn on_words<T>(plan: &Plan, words: Result<T, ExecutionFailure>) -> Result<T, ExecutionFailure> {
    let input = &plan.inputs[0];
    if input.real || input.sized {
        return words;
    }
    words.map_err(limited)
}

fn ranked<T: Element + Copy>(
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
    let expected = on_words(plan, expected);
    assert_eq!(got, expected, "{source}\nargs: {dims}");
    (got, sites.into_iter().map(|(_, lane)| lane).collect())
}

#[test]
fn square_sum_reverse_accumulates_shared_target_in_order() {
    use Constant::{F32, F64};
    let real = "f : Vec F64 n → Vec F64 n\nf(x) ← grad(sum (x * x),x)\n";
    let encode64 = |x: f64| F64(x.to_bits());
    let (result, _) = ranked(real, &[-0.0, 1.5, -2.0], "", encode64);
    assert_eq!(
        result.unwrap(),
        (
            Value::Dense(vec![encode64(0.0), encode64(3.0), encode64(-4.0)]),
            vec![3]
        )
    );
    assert_eq!(
        ranked(real, &[], "", encode64).0.unwrap(),
        (Value::Dense(vec![]), vec![0])
    );
    let single = "f : Vec F32 n → Vec F32 n\nf(x) ← grad(sum (x * x),x)\n";
    let encode32 = |x: f32| F32(x.to_bits());
    let (result, _) = ranked(single, &[-0.0, 1.5, -2.0], "", encode32);
    assert_eq!(
        result.unwrap(),
        (
            Value::Dense(vec![encode32(0.0), encode32(3.0), encode32(-4.0)]),
            vec![3]
        )
    );
    assert!(ranked(single, &[f32::MAX], "", encode32).0.is_err());
    let edge32 = [f32::from_bits(1), -f32::from_bits(1), 1.5e19];
    assert!(ranked(single, &edge32, "", encode32).0.is_ok());
    assert!(ranked(single, &[1.5e19, 1.5e19], "", encode32).0.is_err());
    let edge64 = [f64::from_bits(1), -f64::from_bits(1), 1.2e154];
    assert!(ranked(real, &edge64, "", encode64).0.is_ok());
    assert!(ranked(real, &[1.2e154, 1.2e154], "", encode64).0.is_err());
    let shared_view =
        "f : Matrix F64 m n → Matrix F64 m n\nf(x) ←\n  y ← x → flatten\n  grad(sum (y * y),x)\n";
    let (result, _) = ranked(shared_view, &[1.0, -2.0, 3.0, -4.0], "m=2,n=2", encode64);
    assert_eq!(
        result.unwrap(),
        (
            Value::Dense(vec![
                encode64(2.0),
                encode64(-4.0),
                encode64(6.0),
                encode64(-8.0)
            ]),
            vec![2, 2]
        )
    );
    let flat = "f : Matrix F64 m n → Matrix F64 m n\nf(x) ← grad(sum ((x → flatten) * (x → flatten)),x)\n";
    // Two distinct views of one input accumulate through separate adjoints.
    let inputs = [1.0, -2.0, 3.0, -4.0];
    assert_eq!(
        ranked(flat, &inputs, "m=2,n=2", encode64).0,
        ranked(shared_view, &inputs, "m=2,n=2", encode64).0
    );
}

#[test]
fn fixed_and_inferred_reshape_views_match_reference() {
    use Constant::I64 as I;
    let source = "f : Vec Int n → Matrix Int 2 _\nf(x) ← x → reshape [2,_]\n";
    assert_eq!(
        ranked(source, &[1, 2, 3, 4, 5, 6], "", I).0.unwrap(),
        (
            Value::Dense(vec![I(1), I(2), I(3), I(4), I(5), I(6)]),
            vec![2, 3]
        )
    );
    assert_eq!(
        ranked(source, &[], "", I).0.unwrap(),
        (Value::Dense(vec![]), vec![2, 0])
    );
    assert!(ranked(source, &[1, 2, 3], "", I).0.is_err());
    let zero = "f : Vec Int n → Matrix Int 0 _\nf(x) ← x → reshape [0,_]\n";
    assert!(Program::parse(zero).is_err());
    let fixed = "f : Vec Int n → Matrix Int 2 3\nf(x) ← x → reshape [2,3]\n";
    assert!(ranked(fixed, &[1, 2, 3], "", I).0.is_err());
    let empty_fixed = "f : Vec Int n → Matrix Int 0 3\nf(x) ← x → reshape [0,3]\n";
    assert_eq!(
        ranked(empty_fixed, &[], "", I).0.unwrap(),
        (Value::Dense(vec![]), vec![0, 3])
    );
    let symbolic = "f : Matrix Int m n → Matrix Int n m\nf(x) ← x → reshape [n,m]\n";
    assert_eq!(
        ranked(symbolic, &[1, 2, 3, 4, 5, 6], "m=2,n=3", I)
            .0
            .unwrap(),
        (
            Value::Dense(vec![I(1), I(2), I(3), I(4), I(5), I(6)]),
            vec![3, 2]
        )
    );
    let inferred = "f : Matrix Int m n → Matrix Int n _\nf(x) ← x → reshape [n,_]\n";
    assert!(ranked(inferred, &[], "m=2,n=0", I).0.is_err());
    let product = "f : Matrix Int m n → Matrix Int _ 1\nf(x) ← x → reshape [m*n,1]\n";
    assert_eq!(
        ranked(product, &[1, 2, 3, 4, 5, 6], "m=2,n=3", I)
            .0
            .unwrap(),
        (
            Value::Dense(vec![I(1), I(2), I(3), I(4), I(5), I(6)]),
            vec![6, 1]
        )
    );
    assert_eq!(
        ranked(product, &[], "m=0,n=3", I).0.unwrap(),
        (Value::Dense(vec![]), vec![0, 1])
    );
}

#[test]
fn sliced_views_match_reference_across_axes_and_empty_shapes() {
    use Constant::I64 as I;
    let rows = "f : Matrix Int m n → Matrix Int 2 n\nf(x) ← x → sliceAxis 0 1 3\n";
    assert_eq!(
        ranked(rows, &[1, 2, 3, 4, 5, 6, 7, 8], "m=4,n=2", I)
            .0
            .unwrap(),
        (Value::Dense(vec![I(3), I(4), I(5), I(6)]), vec![2, 2])
    );
    assert!(ranked(rows, &[1, 2], "m=1,n=2", I).0.is_err());
    let columns = "f : Matrix Int m n → Matrix Int m 2\nf(x) ← x → sliceAxis 1 1 3\n";
    assert_eq!(
        ranked(columns, &[1, 2, 3, 4, 5, 6, 7, 8], "m=2,n=4", I)
            .0
            .unwrap(),
        (Value::Dense(vec![I(2), I(3), I(6), I(7)]), vec![2, 2])
    );
    assert_eq!(
        ranked(columns, &[], "m=0,n=4", I).0.unwrap(),
        (Value::Dense(vec![]), vec![0, 2])
    );
    let nested =
        "f : Matrix Int m n → Vec Int _\nf(x) ← x → sliceAxis 0 1 3 → sliceAxis 1 1 3 → flatten\n";
    assert_eq!(
        ranked(nested, &(1..=16).collect::<Vec<_>>(), "m=4,n=4", I)
            .0
            .unwrap(),
        (Value::Dense(vec![I(6), I(7), I(10), I(11)]), vec![4])
    );
    let single = "f : Matrix F32 m n → Matrix F32 m 2\nf(x) ← x → sliceAxis 1 1 3\n";
    let encode = |x: f32| Constant::F32(x.to_bits());
    assert_eq!(
        ranked(
            single,
            &[1.0f32, -0.0, 3.5, 4.0, 5.0, 6.0],
            "m=2,n=3",
            encode
        )
        .0
        .unwrap(),
        (
            Value::Dense(vec![encode(-0.0), encode(3.5), encode(5.0), encode(6.0)]),
            vec![2, 2]
        )
    );
    let real = "f : Matrix F64 m n → Vec F64 _\nf(x) ← x → sliceAxis 1 1 3 → flatten\n";
    let encode = |x: f64| Constant::F64(x.to_bits());
    assert_eq!(
        ranked(real, &[1.0f64, -0.0, 3.5, 4.0, 5.0, 6.0], "m=2,n=3", encode)
            .0
            .unwrap(),
        (
            Value::Dense(vec![encode(-0.0), encode(3.5), encode(5.0), encode(6.0)]),
            vec![4]
        )
    );
}

#[test]
fn flatten_views_retain_roots_and_match_ranked_reference() {
    use Constant::{F32, F64, I64};
    let view_only = "f : Matrix Int m n → Vec Int _\nf(x) ← x → flatten\n";
    let (view, _) = ranked(view_only, &[1, 2, 3, 4], "m=2,n=2", I64);
    assert_eq!(
        view.unwrap(),
        (Value::Dense(vec![I64(1), I64(2), I64(3), I64(4)]), vec![4])
    );
    let swapped = "f : Matrix Int m n → Vec Int _\nf(x) ← x → transpose → flatten\n";
    let (view, _) = ranked(swapped, &[1, 2, 3, 4, 5, 6], "m=2,n=3", I64);
    assert_eq!(
        view.unwrap(),
        (
            Value::Dense(vec![I64(1), I64(4), I64(2), I64(5), I64(3), I64(6)]),
            vec![6]
        )
    );
    let source = "f : Matrix Int m n → Vec Int _\nf(x) ← (x → flatten) + (x → flatten)\n";
    let (result, _) = ranked(source, &[1, 2, 3, 4, 5, 6], "m=2,n=3", I64);
    assert_eq!(
        result.unwrap(),
        (
            Value::Dense(vec![I64(2), I64(4), I64(6), I64(8), I64(10), I64(12)]),
            vec![6]
        )
    );
    let (empty, _) = ranked(source, &[], "m=2,n=0", I64);
    assert_eq!(empty.unwrap(), (Value::Dense(vec![]), vec![0]));
    let overflow = ranked(source, &[i64::MAX], "m=1,n=1", I64).0;
    assert!(overflow.is_err());
    let intermediate =
        "f : Matrix Int m n → Vec Int _\nf(x) ← ((x + x) → flatten) + (x → flatten)\n";
    let (got, _) = ranked(intermediate, &[1, 2, 3, 4], "m=2,n=2", I64);
    assert_eq!(
        got.unwrap(),
        (Value::Dense(vec![I64(3), I64(6), I64(9), I64(12)]), vec![4])
    );
    let f32_source = "f : Matrix F32 m n → F32\nf(x) ← sum (x → flatten)\n";
    let (f32_result, _) = ranked(f32_source, &[1.5f32, 2.5], "m=1,n=2", |x| F32(x.to_bits()));
    assert_eq!(
        f32_result.unwrap(),
        (Value::Scalar(F32(4f32.to_bits())), vec![])
    );
    let real_source = "f : Matrix F64 m n → F64\nf(x) ← sum (x → flatten)\n";
    let (real_result, _) = ranked(real_source, &[1.5f64, 2.5], "m=1,n=2", |x| F64(x.to_bits()));
    assert_eq!(
        real_result.unwrap(),
        (Value::Scalar(F64(4f64.to_bits())), vec![])
    );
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
    let length = "f : Vec F64 n → F64\nf(x) ← length x\n";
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
fn embedding_gathers_rows_and_stops_at_the_first_bad_token() {
    let encode = |x: f32| Constant::F32(x.to_bits());
    let source =
        "f : Matrix F32 v d × Vec F32 t → Matrix F32 t d\nf(table,ids) ← embedding(table,ids)\n";
    let table = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
    let with = |ids: &[f32]| [table.as_slice(), ids].concat();
    let (got, lanes) = ranked(source, &with(&[2.0, -0.0, 2.0]), "v=3,d=2,t=3", encode);
    assert_eq!(
        got,
        Ok((
            Value::Dense([5.0, 6.0, 1.0, 2.0, 5.0, 6.0].map(encode).to_vec()),
            vec![3, 2]
        ))
    );
    assert!(lanes.is_empty());
    for bad in [-1.0, 3.0, 0.5, f32::MAX] {
        let (got, lanes) = ranked(source, &with(&[1.0, bad, -1.0]), "v=3,d=2,t=3", encode);
        assert_eq!(got.unwrap_err().operation.as_deref(), Some("embedding"));
        assert_eq!(lanes, [Some(1)], "{bad}");
    }
    // Zero-width rows and an empty table still check every ID.
    let (got, lanes) = ranked(source, &[0.0f32, 3.0], "v=3,d=0,t=2", encode);
    assert_eq!(got.unwrap_err().class, FailureClass::Bounds);
    assert_eq!(lanes, [Some(1)]);
    let (got, lanes) = ranked(source, &[0.0f32], "v=0,d=2,t=1", encode);
    assert_eq!(got.unwrap_err().class, FailureClass::Bounds);
    assert_eq!(lanes, [Some(0)]);
    let (got, _) = ranked::<f32>(source, &[], "v=0,d=2,t=0", encode);
    assert_eq!(got.unwrap().1, [0, 2]);
}

#[test]
fn checked_exp_matches_reference_bits_and_first_failing_lane() {
    let encode = |x: f64| Constant::F64(x.to_bits());
    let dense = "f : Matrix F64 m n → Matrix F64 m n\nf(x) ← exp x\n";
    let inputs = [
        0.0,
        -0.0,
        1e-300,
        709.782712893384,
        -745.1332191019411,
        -746.0,
    ];
    let (got, lanes) = ranked(dense, &inputs, "m=2,n=3", encode);
    let Ok((Value::Dense(cells), shape)) = got else {
        panic!("{got:?}")
    };
    assert_eq!(shape, [2, 3]);
    assert_eq!(cells, inputs.map(|x| encode(x.exp())));
    assert!(lanes.is_empty());
    // Row-major logical lanes: the first nonfinite cell wins, and a failed
    // exp prevents the following reduction.
    let (got, lanes) = ranked(
        dense,
        &[1.0, 2.0, 3.0, 4.0, 710.0, 1000.0],
        "m=2,n=3",
        encode,
    );
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("exp"));
    assert_eq!(lanes, [Some(4)]);
    let then_sum = "f : Vec F64 n → F64\nf(x) ← sum (exp x)\n";
    let (got, lanes) = ranked(then_sum, &[709.7, 1000.0, 709.7], "", encode);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("exp"));
    assert_eq!(lanes, [Some(1)]);
    let (got, lanes) = ranked(then_sum, &[709.7, 709.7, 0.0], "", encode);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sum"));
    assert_eq!(lanes, [Some(1)]);
    // Scalar exp after a reduction runs the rank-zero kernel at lane 0.
    let scalar = "f : Vec F64 n → F64\nf(x) ← exp (sum x)\n";
    assert_eq!(
        ranked(scalar, &[0.25, 0.5], "", encode).0,
        Ok((Value::Scalar(encode(0.75f64.exp())), vec![]))
    );
    let (got, lanes) = ranked(scalar, &[400.0, 400.0], "", encode);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("exp"));
    assert_eq!(lanes, [Some(0)]);
    // A view of a single number stays outside the native subset.
    let program = Program::parse("f : Vec F64 n → F64\nf(x) ← (sum x) → compact\n").unwrap();
    let Err(refusal) = program.native_array(None) else {
        panic!("compact lowered")
    };
    assert_eq!(refusal.class, FailureClass::UnsupportedTarget, "{refusal}");
    assert!(
        refusal.message.contains("scalar compact needs"),
        "{refusal}"
    );
}

#[test]
fn sign_and_its_reverse_match_the_oracle_at_either_zero() {
    let int = "f : Matrix Int m n → Matrix Int n m\nf(x) ← x → transpose → sign\n";
    let (got, _) = ranked(int, &[-3, i64::MAX, 0, i64::MIN], "m=2,n=2", Constant::I64);
    let expected = [-1, 0, 1, -1].map(Constant::I64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2, 2])));
    let encode32 = |x: f32| Constant::F32(x.to_bits());
    let single = "f : Vec F32 n → Vec F32 n\nf(x) ← x → sign\n";
    let inputs = [-0.0, 0.0, -f32::from_bits(1), f32::MAX];
    let (got, _) = ranked(single, &inputs, "", encode32);
    let expected = [0.0, 0.0, -1.0, 1.0].map(encode32);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![4])));
    let encode = |x: f64| Constant::F64(x.to_bits());
    let reverse = "f : Vec F64 n → Vec F64 n\nf(x) ← grad(sum ((x → sign) × x),x)\n";
    let (got, _) = ranked(reverse, &[-0.5, 1e300], "", encode);
    assert_eq!(
        got,
        Ok((Value::Dense([-1.0, 1.0].map(encode).to_vec()), vec![2]))
    );
    let (got, _) = ranked(reverse, &[-0.5, -0.0], "", encode);
    let failure = got.unwrap_err();
    assert!(
        failure
            .message
            .contains("sign derivative undefined at zero"),
        "{failure}"
    );
}

#[test]
fn sqrt_and_its_reverse_match_the_oracle_at_zero_and_below() {
    let encode32 = |x: f32| Constant::F32(x.to_bits());
    let encode64 = |x: f64| Constant::F64(x.to_bits());
    let single = "f : Vec F32 n → Vec F32 n\nf(x) ← x → sqrt\n";
    let inputs = [-0.0, 2.0, f32::from_bits(1), f32::MAX];
    let (got, _) = ranked(single, &inputs, "", encode32);
    let expected = inputs.map(|x| encode32(x.sqrt()));
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![4])));
    let double = "f : Matrix F64 m n → Matrix F64 n m\nf(x) ← x → transpose → sqrt\n";
    let (got, _) = ranked(
        double,
        &[-0.0, 2.0, f64::from_bits(1), 9.0],
        "m=2,n=2",
        encode64,
    );
    let expected = [-0.0, f64::from_bits(1).sqrt(), 2f64.sqrt(), 3.0].map(encode64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2, 2])));
    // Logical order after the transpose decides the reported lane.
    let (got, lanes) = ranked(double, &[1.0, -1.0, 4.0, -1.0], "m=2,n=2", encode64);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sqrt"));
    assert_eq!(lanes, [Some(2)]);
    let scalar = "f : Vec F64 n → F64\nf(x) ← sqrt (sum x)\n";
    let (got, lanes) = ranked(scalar, &[1.0, -3.0], "", encode64);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sqrt"));
    assert_eq!(lanes, [Some(0)]);

    let reverse = "f : Vec F64 n → Vec F64 n\nf(x) ← grad(sum (x → sqrt),x)\n";
    let (got, _) = ranked(reverse, &[4.0, 0.25], "", encode64);
    let expected = [0.25, 1.0].map(encode64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2])));
    for zero in [0.0, -0.0] {
        let (got, lanes) = ranked(reverse, &[1.0, zero], "", encode64);
        let failure = got.unwrap_err();
        assert!(
            failure
                .message
                .contains("sqrt derivative undefined at zero")
        );
        assert_eq!(lanes, [None]);
    }
}

#[test]
fn abs_and_its_reverse_match_the_oracle_at_zero_and_the_integer_minimum() {
    let int = "f : Matrix Int m n → Matrix Int n m\nf(x) ← x → transpose → abs\n";
    let (got, lanes) = ranked(int, &[-3, i64::MAX, 0, -i64::MAX], "m=2,n=2", Constant::I64);
    let expected = [3, 0, i64::MAX, i64::MAX].map(Constant::I64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2, 2])));
    assert!(lanes.is_empty());
    // Logical order after the transpose decides the reported lane.
    let (got, lanes) = ranked(int, &[0, i64::MIN, 0, i64::MIN], "m=2,n=2", Constant::I64);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("abs"));
    assert_eq!(lanes, [Some(2)]);

    let encode32 = |x: f32| Constant::F32(x.to_bits());
    let encode64 = |x: f64| Constant::F64(x.to_bits());
    let single = "f : Vec F32 n → Vec F32 n\nf(x) ← x → abs\n";
    let (got, _) = ranked(single, &[-0.0, 0.0, -f32::MAX, 1.5], "", encode32);
    let expected = [0.0, 0.0, f32::MAX, 1.5].map(encode32);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![4])));
    let double = "f : Vec F64 n → Vec F64 n\nf(x) ← x → abs\n";
    let inputs = [-0.0, 0.0, -f64::from_bits(1), f64::MAX];
    let (got, _) = ranked(double, &inputs, "", encode64);
    let expected = [0.0, 0.0, f64::from_bits(1), f64::MAX].map(encode64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![4])));

    for flat in ["x", "x → flatten"] {
        let source =
            format!("f : Matrix F64 m n → Matrix F64 m n\nf(x) ← grad(sum ({flat} → abs),x)\n");
        let (got, _) = ranked(&source, &[-0.5, 2.0, 1e-300, -1e300], "m=2,n=2", encode64);
        let expected = [-1.0, 1.0, 1.0, -1.0].map(encode64);
        assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2, 2])));
        // The forward sum fails before a zero reaches the reverse pass.
        let inputs = [0.0, f64::MAX, f64::MAX, 0.0];
        let (got, _) = ranked(&source, &inputs, "m=2,n=2", encode64);
        assert_eq!(got.unwrap_err().operation.as_deref(), Some("sum"));
        let (got, lanes) = ranked(&source, &[1.0, -0.0, 0.0, 1.0], "m=2,n=2", encode64);
        let failure = got.unwrap_err();
        assert!(failure.message.contains("abs derivative undefined at zero"));
        // The reference names the step, not a position.
        assert_eq!(lanes, [None]);
    }
    let single = "f : Vec F32 n → Vec F32 n\nf(x) ← grad(sum (x → abs),x)\n";
    let (got, _) = ranked(single, &[-0.5, 2.0], "", encode32);
    let expected = [-1.0, 1.0].map(encode32);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2])));
    assert!(ranked(single, &[], "", encode32).0.is_ok());
    let weighted = "f : Vec F64 n → Vec F64 n\nf(x) ← grad(sum ((x → abs) * x),x)\n";
    assert!(ranked(weighted, &[-0.5, 2.0], "", encode64).0.is_ok());
    assert!(ranked(weighted, &[-0.5, 0.0], "", encode64).0.is_err());
}

#[test]
fn f32_layer_norm_matches_the_oracle_at_its_limits() {
    let encode = |x: f32| Constant::F32(x.to_bits());
    let forward = "f : Matrix F32 m n → Matrix F32 m n\nf(x) ← x → layerNorm 1\n";
    // A constant row, even at the largest magnitude, becomes zeros.
    let rows = [0.1, 0.1, 0.1, f32::MAX, f32::MAX, f32::MAX];
    let (got, _) = ranked(forward, &rows, "m=2,n=3", encode);
    assert_eq!(got, Ok((Value::Dense(vec![encode(0.0); 6]), vec![2, 3])));
    let statistics = |rows: &[f32], dims: &str, fails: bool| {
        let (got, lanes) = ranked(forward, rows, dims, encode);
        assert_eq!(got.is_err(), fails, "{rows:?}");
        if let Err(failure) = got {
            assert!(failure.message.contains("non-finite layerNorm statistics"));
            assert_eq!(lanes, [None]);
        }
    };
    // The difference, the sum, the square and the sum of squares overflow.
    statistics(&[1.0, 2.0, f32::MAX, -f32::MAX], "m=2,n=2", true);
    statistics(&[0.0, 3e38, 3e38], "m=1,n=3", true);
    statistics(&[0.0, 4e19], "m=1,n=2", true);
    statistics(&[1.8e19, -1.8e19], "m=1,n=2", true);
    statistics(&[1.2e19, -1.2e19], "m=1,n=2", false);
    // An empty axis fails even without rows.
    for dims in ["m=2,n=0", "m=0,n=0"] {
        let (got, _) = ranked(forward, &[], dims, encode);
        assert_eq!(got.unwrap_err().class, FailureClass::Bounds);
    }
    assert!(ranked(forward, &[], "m=0,n=3", encode).0.is_ok());

    let reverse = "f : Matrix F32 m n × Matrix F32 m n → Matrix F32 m n\n\
                   f(x,z) ← grad(sum ((x → layerNorm 1) × z),x)\n";
    // The norm of a constant row is zero, so only the factor reaches the
    // gradient, multiplied by 1 / sqrt(1e-5).
    let flat = [2.0, 2.0, 1e36, -1e36];
    assert!(ranked(reverse, &flat, "m=1,n=2", encode).0.is_ok());
    let steep = [2.0, 2.0, 2e36, -2e36];
    let (got, _) = ranked(reverse, &steep, "m=1,n=2", encode);
    assert!(got.unwrap_err().message.contains("non-finite gradient"));
}

/// `a` occurs only in the product `a*b`, so it comes from the entry.
#[test]
fn reshapes_take_a_factor_of_an_input_axis_from_the_entry() {
    use Constant::I64 as I;
    let run = |result: &str, axes: &str, count: i64, dims: &str| {
        let source =
            format!("f : Matrix Int a*b 2 × Vec Int b → {result}\nf(x,y) ← x → reshape [{axes}]\n");
        let cells: Vec<_> = (0..count).collect();
        ranked(&source, &cells, dims, I).0
    };
    let shape = |result, axes, count, dims| run(result, axes, count, dims).unwrap().1;
    let array = "Array Int [a,b,2]";
    // `a` is solved from the number of values, or given.
    assert_eq!(shape(array, "a,b,2", 14, "b=2"), [3, 2, 2]);
    assert_eq!(shape(array, "a,b,2", 14, "a=3,b=2"), [3, 2, 2]);
    // No quotient could give this one.
    assert_eq!(shape(array, "a,b,2", 0, "a=3,b=0"), [3, 0, 2]);
    assert_eq!(shape("Matrix Int 2 a*b", "2,a*b", 14, "b=2"), [2, 6]);
    assert_eq!(shape("Matrix Int 2*a b", "2*a,b", 14, "b=2"), [6, 2]);
    assert_eq!(shape("Matrix Int a _", "a,_", 14, "b=2"), [3, 4]);
    for (result, axes, count, dims, message) in [
        (
            "Matrix Int a a",
            "a,a",
            14,
            "b=2",
            "reshape changes element count",
        ),
        ("Matrix Int a _", "a,_", 2, "a=0,b=2", "zero divisor"),
        ("Matrix Int a*a _", "a*a,_", 14, "b=2", "exact divisibility"),
        (array, "a,b,2", 0, "a=4000000000,b=0", "element limit"),
    ] {
        let failure = run(result, axes, count, dims).unwrap_err();
        assert!(failure.message.contains(message), "{axes}: {failure}");
    }
}

#[test]
fn cross_entropy_reports_the_first_failing_row() {
    let encode = |x: f32| Constant::F32(x.to_bits());
    let source = "f : Matrix F32 m n × Vec F32 m → Vec F32 m\nf(x,t) ← crossEntropy(x,t)\n";
    let run = |rows: [f32; 4], labels: [f32; 2]| {
        let cells = [&rows[..], &labels].concat();
        ranked(source, &cells, "m=2,n=2", encode)
    };
    // The distance to the maximum overflows for a label, not for a weight.
    let wide = [f32::MAX, f32::MIN, 1.0, 1.0];
    let (got, _) = run(wide, [0.0, 1.0]);
    let expected = [0.0, 2f32.ln()].map(encode).to_vec();
    assert_eq!(got, Ok((Value::Dense(expected), vec![2])));
    for (rows, labels, class, message) in [
        (
            wide,
            [1.0, 1.0],
            FailureClass::Arithmetic,
            "non-finite cross entropy",
        ),
        (
            wide,
            [1.0, 2.0],
            FailureClass::Arithmetic,
            "non-finite cross entropy",
        ),
        (wide, [2.0, 1.0], FailureClass::Bounds, "invalid token ID"),
        (wide, [0.0, 0.5], FailureClass::Bounds, "invalid token ID"),
    ] {
        let (got, lanes) = run(rows, labels);
        let failure = got.unwrap_err();
        assert_eq!(failure.class, class, "{labels:?}");
        assert!(failure.message.contains(message), "{labels:?}: {failure}");
        assert_eq!(lanes, [None]);
    }
}

#[test]
fn compact_copies_the_logical_elements() {
    let source =
        "f : Matrix Int m n → Matrix Int _ _\nf(x) ← x → transpose → sliceAxis 0 1 3 → compact\n";
    let (got, _) = ranked(source, &[1, 2, 3, 4, 5, 6], "m=2,n=3", Constant::I64);
    let expected = [2, 5, 3, 6].map(Constant::I64);
    assert_eq!(got, Ok((Value::Dense(expected.to_vec()), vec![2, 2])));
    let program = Program::parse(source).unwrap();
    let entry = program.native_array(None).unwrap();
    // One stage owns the copy; an alias would keep the parent alive.
    assert!(matches!(
        entry.steps.last(),
        Some(StepAction::Run(Stage {
            kernel: Kernel::SwapAxes { axes: [0, 0], .. },
            ..
        }))
    ));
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
        .unwrap();
    assert_eq!(expected.fields[0].1, "9223372036854775808");
    assert!(stopped(&actual));
    assert_eq!(actual.operation.as_deref(), Some("sum"));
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
fn vector_take_is_a_checked_prefix_view_matching_the_interpreter() {
    use Constant::I64 as I;
    let max = i64::MAX;
    let rows: &[(&str, &[&[i64]])] = &[
        (
            "f(xs) ← xs → take 3 → sum\n",
            &[
                &[1, 2, 3, 400],
                &[1, 2, 3],
                &[],
                &[1, 2],
                &[max, 1, 7],
                &[1, 2, 3, max, max],
            ],
        ),
        (
            "f(xs) ← xs → take 3 → take 2\n",
            &[&[5, 6, 7, 8], &[5, 6], &[-4, 9, 1]],
        ),
        (
            "f(xs) ← (xs → take 2) + (xs → take 2)\n",
            &[&[1, 2, 3], &[1], &[max, 0]],
        ),
        ("f(xs) ← xs → take 0 → length\n", &[&[], &[1, 2]]),
        ("f(xs) ← xs → take 18446744073709551615 → sum\n", &[&[1]]),
    ];
    for (source, inputs) in rows {
        let program = Program::parse(source).unwrap();
        let entry = program.native_array(None).unwrap();
        assert!(
            entry
                .steps
                .iter()
                .any(|step| matches!(step, StepAction::Take { .. })),
            "{source}"
        );
        for xs in *inputs {
            let cells = xs.iter().copied().map(I).collect::<Vec<_>>();
            let got = run(&entry, &cells, "", &mut vec![]);
            let expected = program
                .graph
                .run_with_failure(xs.to_vec(), false, crate::Value::clone)
                .map(|output| output.fields.into_iter().next().unwrap().1);
            match (got, expected) {
                (Ok((Value::Scalar(I(got)), shape)), Ok(crate::Value::Int(want))) => {
                    assert!(shape.is_empty());
                    assert_eq!(got, want, "{source} {xs:?}");
                }
                (Ok((Value::Dense(got), shape)), Ok(crate::Value::Vector(want))) => {
                    assert_eq!(shape, [want.len()], "{source} {xs:?}");
                    assert_eq!(got, want.iter().copied().map(I).collect::<Vec<_>>());
                }
                (Err(got), Err(want)) => assert_eq!(got, want, "{source} {xs:?}"),
                (Err(got), Ok(crate::Value::Large(_))) if stopped(&got) => {}
                (got, want) => panic!("{source} {xs:?}: {got:?} vs {want:?}"),
            }
        }
    }
    // Statically impossible takes are refused before any native lowering.
    assert!(Program::parse("f(xs) : Vec Int 1 → Int ← xs → take 2 → sum\n").is_err());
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
        slice_value,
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
    let expected = linked.execution_failure(limited(
        program
            .arrays
            .as_ref()
            .unwrap()
            .evaluate_checked(&xs, "m=1,n=2", false, false)
            .unwrap_err(),
    ));
    assert_eq!(got, expected);
    assert_eq!(got.declaration.unwrap().file, Some(helper));
    assert_eq!(got.call.unwrap().file, Some(main));
    assert_eq!(sites[0].1, Some(1));
}

/// `examples/matmul.tes` as the linker lowers it.
const MATMUL: &str =
    "multiply : Matrix Int m k × Matrix Int k n → Matrix Int m n\nmultiply(a, b) ← a @ b\n";

#[test]
fn matrix_products_return_rectangular_and_batched_row_major_results() {
    use Constant::I64 as I;
    let values = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    assert_eq!(
        ranked(MATMUL, &values, "m=2,k=3,n=2", I).0,
        Ok((Value::Dense([58, 64, 139, 154].map(I).into()), vec![2, 2])),
    );
    let batched = "f : Array Int [b,m,k] × Array Int [b,k,n] → Array Int [b,m,n]\nf(x,y) ← x @ y\n";
    assert_eq!(
        ranked(batched, &[1, 2, 3, 4, 5, 6, 7, 8], "b=2,m=1,k=2,n=1", I).0,
        Ok((Value::Dense([17, 53].map(I).into()), vec![2, 1, 1])),
    );
    assert_eq!(
        ranked(batched, &[], "b=0,m=1,k=2,n=1", I).0,
        Ok((Value::Dense(vec![]), vec![0, 1, 1])),
    );
    let (outcome, lanes) = ranked(
        batched,
        &[1, 2, 3, i64::MAX, 5, 6, 7, 8],
        "b=2,m=1,k=2,n=1",
        I,
    );
    assert!(stopped(&outcome.unwrap_err()));
    assert_eq!(lanes, [Some(1)]);
}

#[test]
fn zero_matrix_axes_skip_products_and_zero_depth_initializes_staging() {
    use Constant::I64 as I;
    for (m, k, n) in [(0, 3, 2), (2, 0, 3), (3, 2, 0)] {
        let inputs = vec![i64::MAX; m * k + k * n];
        let dims = format!("m={m},k={k},n={n}");
        assert_eq!(
            ranked(MATMUL, &inputs, &dims, I).0,
            Ok((Value::Dense(vec![I(0); m * n]), vec![m, n])),
        );
    }
    let (result, lanes) = ranked(MATMUL, &[], "m=4097,k=0,n=4096", I);
    let failure = result.unwrap_err();
    assert_eq!(failure.class, FailureClass::ResourceLimit);
    assert_eq!(failure.counts.unwrap().observed, 4097 * 4096);
    assert!(lanes.is_empty());
    let program = Program::parse(MATMUL).unwrap();
    let entry = program.native_array(None).unwrap();
    let module = entry.verified().unwrap();
    let StepAction::Run(stage) = entry.steps.last().unwrap() else {
        unreachable!();
    };
    let call = entry
        .prepare(entry.steps.len() - 1, stage, &[vec![2, 0], vec![0, 3]])
        .unwrap();
    let mut buffers = [vec![], vec![], vec![I(99); 6]].map(|cells| eval::Buffer {
        element: ssa::Scalar::I64,
        cells,
    });
    let args = (0..3)
        .map(eval::Value::Buffer)
        .chain(call.scalars.iter().copied().map(eval::Value::from))
        .collect::<Vec<_>>();
    let result = eval::execute(
        module,
        stage.function,
        &args,
        &mut buffers,
        eval::Limits::default(),
    );
    assert_eq!(result.outcome, Ok(vec![]));
    assert_eq!(buffers[2].cells, [I(0); 6]);
}

#[test]
fn transpose_materializes_before_matmul_but_raw_noncanonical_views_refuse() {
    use Constant::I64 as I;
    let source =
        "f : Matrix Int k m × Matrix Int k n → Matrix Int m n\nf(a,b) ← (a → transpose) @ b\n";
    let inputs = [1, 4, 2, 5, 3, 6, 7, 8, 9, 10, 11, 12];
    assert_eq!(
        ranked(source, &inputs, "m=2,k=3,n=2", I).0,
        Ok((Value::Dense([58, 64, 139, 154].map(I).into()), vec![2, 2])),
    );
    let program = Program::parse(MATMUL).unwrap();
    let entry = program.native_array(None).unwrap();
    let views = [
        DenseInput {
            shape: &[2, 3],
            strides: &[1, 2],
            offset: 0,
            backing_len: 6,
        },
        DenseInput {
            shape: &[3, 2],
            strides: &[2, 1],
            offset: 0,
            backing_len: 6,
        },
    ];
    let failure = entry
        .bind_shaped(&views)
        .err()
        .expect("noncanonical ABI input is rejected");
    assert!(failure.message.contains("not canonical row-major"));
}

#[test]
fn adverse_matrix_cases_keep_cell_and_depth_priority_and_distinct_sites() {
    use Constant::I64 as I;
    let program = Program::parse(MATMUL).unwrap();
    let reference = program.arrays.as_ref().unwrap();
    let entry = program.native_array(None).unwrap();
    let StepAction::Run(stage) = entry.steps.last().unwrap() else {
        unreachable!();
    };
    let product = stage.sites.arithmetic.unwrap();
    let sum = stage.sites.accumulation.unwrap();
    assert_ne!(product, sum);
    let (m, k, n) = (3, 7, 5);
    let dims = "m=3,k=7,n=5";
    let mut left = vec![0; m * k];
    let mut right = vec![0; k * n];

    let check = |left: &[i64], right: &[i64], dims: &str, site, lane, message: &str| {
        let input = [left, right].concat();
        let mut failures = vec![];
        let got = run(
            &entry,
            &input.iter().copied().map(I).collect::<Vec<_>>(),
            dims,
            &mut failures,
        )
        .unwrap_err();
        let expected = reference
            .evaluate_checked(&input, dims, false, false)
            .unwrap_err();
        assert!(expected.message.contains(message));
        assert_eq!(got, limited(expected));
        assert_eq!(failures, [(site, Some(lane))]);
    };

    // The small last-product, competing, and row-vs-column vectors from
    // performance/native-ir/research/adverse.py.
    left[m * k - 1] = i64::MAX;
    right[k * n - 1] = 2;
    check(&left, &right, dims, product, 14, "matmul product overflow");
    left[..2].copy_from_slice(&[i64::MAX, 1]);
    right[0] = 1;
    right[n] = 1;
    check(&left, &right, dims, sum, 0, "matmul sum overflow");
    left.fill(0);
    right.fill(0);
    left[0] = i64::MAX;
    left[k + 1] = i64::MAX;
    right[n - 1] = 2;
    right[n] = 2;
    check(&left, &right, dims, product, 4, "matmul product overflow");

    // An overflowing prefix beats a later multiplication in the same cell.
    check(
        &[i64::MAX, 1, i64::MAX],
        &[1, 1, 2],
        "m=1,k=3,n=1",
        sum,
        0,
        "matmul sum overflow",
    );
}

#[test]
fn matrix_failure_wins_over_a_following_sum_failure() {
    use Constant::I64 as I;
    let source = "f : Matrix Int m k × Matrix Int k n → Int\nf(a,b) ← sum (a @ b)\n";
    let mut input = [i64::MAX, 1, 1, 0, 2, 0, 1, 0];
    let (got, lanes) = ranked(source, &input, "m=1,k=2,n=3", I);
    let failure = got.unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("matmul"));
    assert!(stopped(&failure));
    assert_eq!(lanes, [Some(2)]);
    input[4] = 0;
    let (got, lanes) = ranked(source, &input, "m=1,k=2,n=3", I);
    assert_eq!(got.unwrap_err().operation.as_deref(), Some("sum"));
    assert_eq!(lanes, [Some(1)]);
}

#[test]
fn floating_matrix_products_keep_operand_precision_and_the_rust_diagnostic() {
    let f32s = "f : Matrix F32 m k × Matrix F32 k n → Matrix F32 m n\nf(a,b) ← a @ b\n";
    let f64s = "f : Matrix F64 m k × Matrix F64 k n → Matrix F64 m n\nf(a,b) ← a @ b\n";
    let f32v = |x: f32| Constant::F32(x.to_bits());
    let f64v = |x: f64| Constant::F64(x.to_bits());
    let data = [16_777_216.0_f32, 1.0, -16_777_216.0, 1.0, 1.0, 1.0];
    assert_eq!(
        ranked(f32s, &data, "m=1,k=3,n=1", f32v).0,
        Ok((Value::Dense(vec![f32v(0.0)]), vec![1, 1])),
    );
    assert_eq!(
        ranked(f64s, &data.map(f64::from), "m=1,k=3,n=1", f64v).0,
        Ok((Value::Dense(vec![f64v(1.0)]), vec![1, 1])),
    );
    let (got, lanes) = ranked(f32s, &[f32::MAX, 2.0], "m=1,k=1,n=1", f32v);
    assert!(
        got.unwrap_err()
            .message
            .contains("non-finite matrix product")
    );
    assert_eq!(lanes, [Some(0)]);
    let (got, lanes) = ranked(f64s, &[f64::MAX, f64::MAX, 1.0, 1.0], "m=1,k=2,n=1", f64v);
    assert!(
        got.unwrap_err()
            .message
            .contains("non-finite matrix product")
    );
    assert_eq!(lanes, [Some(0)]);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn emitted_matrix_kernel_obeys_the_private_word_and_failure_abi() {
    use crate::native_ssa::llvm::toolchain::{Helper, Optimization};
    use std::{fs, process::Command};

    let Some(helper) = Helper::for_tests() else {
        return;
    };
    let program = Program::parse(MATMUL).unwrap();
    let entry = program.native_array(None).unwrap();
    let StepAction::Run(stage) = entry.steps.last().unwrap() else {
        unreachable!();
    };
    let id = stage.function.0;
    let product = stage.sites.arithmetic.unwrap().0;
    let sum = stage.sites.accumulation.unwrap().0;
    let module = entry.verified().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ir = dir.path().join("matrix.ll");
    let object = dir.path().join("matrix.o");
    let fixture = dir.path().join("fixture.c");
    let executable = dir.path().join("fixture");
    fs::write(&ir, ssa::llvm::emit(module, &[]).unwrap()).unwrap();
    fs::write(
        &fixture,
        format!(
            r#"
#include <assert.h>
#include <stdint.h>
extern uint32_t tessera_fn_{id}(const uint64_t *, uint64_t *, uint64_t *);

int main(void) {{
    int64_t a[] = {{1, 2, 3, 4, 5, 6}};
    int64_t b[] = {{7, 8, 9, 10, 11, 12}};
    int64_t out[] = {{99, 99, 99, 99, 99, 99}};
    uint64_t failure[3] = {{0}};
    uint64_t args[] = {{(uintptr_t)a, 6, (uintptr_t)b, 6, (uintptr_t)out, 4, 1, 2, 3, 2}};
    assert(tessera_fn_{id}(args, 0, failure) == 0);
    assert(out[0] == 58 && out[1] == 64 && out[2] == 139 && out[3] == 154 && out[4] == 99);

    a[5] = INT64_MAX;
    b[4] = 0;
    b[5] = 2;
    assert(tessera_fn_{id}(args, 0, failure) == 1);
    assert(failure[0] == {product} && failure[1] == 1 && failure[2] == 3);

    a[0] = INT64_MAX;
    a[1] = 1;
    b[0] = 1;
    b[2] = 1;
    assert(tessera_fn_{id}(args, 0, failure) == 1);
    assert(failure[0] == {sum} && failure[1] == 1 && failure[2] == 0);

    uint64_t empty_depth[] = {{0, 0, 0, 0, (uintptr_t)out, 6, 1, 2, 0, 3}};
    assert(tessera_fn_{id}(empty_depth, 0, failure) == 0);
    for (unsigned i = 0; i < 6; ++i) assert(out[i] == 0);
    return 0;
}}
"#
        ),
    )
    .unwrap();

    let execute = |platform: &str| {
        let link = Command::new("cc")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
            .arg(&fixture)
            .arg(&object)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "{platform}: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let output = Command::new(&executable).output().unwrap();
        assert!(
            output.status.success(),
            "{platform}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    for (level, name) in [(Optimization::O0, "LLVM O0"), (Optimization::O3, "LLVM O3")] {
        helper.compile_object(&ir, &object, level).unwrap();
        execute(name);
    }
    #[cfg(feature = "native-cranelift")]
    {
        fs::write(&object, ssa::clif::emit(module, &[]).unwrap()).unwrap();
        execute("Cranelift");
    }
}

#[test]
fn contracted_vector_entries_refuse_the_in_process_runner() {
    let program = Program::parse("requires input nonempty\nf(xs) ← xs → sort").unwrap();
    assert!(program.has_contracts());
    let entry = program.native_array(None).unwrap();
    let Err(error) = entry.bind_flat(1, "") else {
        panic!("the kernel runner cannot check contract clauses");
    };
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
    assert_eq!(error.operation.as_deref(), Some("contract"));
    // Clauses without a shared rule are refused when lowering, not skipped.
    let rank = Program::parse("ensures result ∈ input\nf(xs) ← xs → sum").unwrap();
    let Err(error) = rank.native_array(None) else {
        panic!("rank properties have no native contract rule");
    };
    assert!(
        error.message.contains("not supported by CPU builds"),
        "{error:?}"
    );
}

#[test]
fn bounded_inputs_refuse_the_in_process_runner() {
    for source in [
        "f : Matrix Int[0..255] m n → Vec Int m\nf(x) ← x → sumAxis 1",
        "f : Vec Int[0..255] n → Int\nf(x) ← sum x",
    ] {
        let program = Program::parse(source).unwrap();
        let entry = program.native_array(None).unwrap();
        let Err(error) = entry.bind_flat(1, "") else {
            panic!("the kernel runner cannot check bounds");
        };
        assert_eq!(error.class, FailureClass::UnsupportedTarget);
        assert!(error.message.contains("refined inputs"), "{error:?}");
    }
}
