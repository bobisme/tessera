use tessera::array_view::ArrayView;
use tessera::composite::{
    AdamWOptions, ArrayRecord, GroupedAdamW, InputGroup, ParameterTie, Program, TensorLeaf,
};

fn field<T>(name: &str, value: T) -> (String, T) {
    (name.into(), value)
}

fn input(name: &str) -> InputGroup {
    InputGroup::Input(name.into())
}

fn tensor<T>(shape: &[usize], values: &[T]) -> ArrayRecord<T>
where
    T: Copy,
{
    ArrayRecord::Tensor(TensorLeaf {
        shape: shape.to_vec(),
        values: values.to_vec(),
    })
}

fn record<T>(fields: Vec<(String, ArrayRecord<T>)>) -> ArrayRecord<T> {
    ArrayRecord::Record(fields)
}

const TWO_BLOCKS: &str = "\
apply : Matrix F32 1 n × Matrix F32 n m × Matrix F32 m k → Matrix F32 1 k
apply(x, w1, w2) ← (x @ w1) @ w2";

fn blocks() -> InputGroup {
    let block = |name| InputGroup::Record(vec![field("weight", input(name))]);
    InputGroup::Record(vec![
        field("second", block("w2")),
        field("x", input("x")),
        field("first", block("w1")),
    ])
}

#[test]
fn named_blocks_bind_axes_and_execute_in_flat_argument_order() {
    let program = Program::parse(TWO_BLOCKS).unwrap();
    let grouped = program.group_inputs(&blocks()).unwrap();
    let first = tensor(&[2, 3], &[1., 2., 3., 4., 5., 6.]);
    let second = tensor(&[3, 1], &[7., 8., 9.]);
    let value = record(vec![
        field("first", record(vec![field("weight", first.clone())])),
        field("second", record(vec![field("weight", second.clone())])),
        field("x", tensor(&[1, 2], &[1., -1.])),
    ]);
    assert_eq!(value.project(&["first", "weight"]), Some(&first));
    assert_eq!(value.project(&["second", "weight"]), Some(&second));
    assert_eq!(value.project(&["weight"]), None);
    assert_eq!(
        grouped.run_f32(&value).unwrap(),
        program
            .run_f32(
                &[1., -1., 1., 2., 3., 4., 5., 6., 7., 8., 9.],
                "n=2,m=3,k=1"
            )
            .unwrap()
    );
}

#[test]
fn product_extents_and_sliced_reshape_match_flat_grouped_gradients() {
    let source = "f : Matrix F32 b*c 3 × Vec F32 c → F32
f(x,witness) ←
  window ← x → reshape [b,_,3] → sliceAxis 2 1 3 → swapAxes 1 2
  flat ← window → reshape [b*c,2]
  sum (flat²)";
    let data = (1..=18).map(|i| i as f32).collect::<Vec<_>>();
    let witness = [0.; 3];
    let flat_data = [&data[..], &witness].concat();
    let grouped_input = |rows, count| {
        record(vec![
            field("batch", tensor(&[count], &vec![0.; count])),
            field("weights", tensor(&[rows, 3], &data[..rows * 3])),
        ])
    };
    let schema = InputGroup::Record(vec![
        field("weights", input("x")),
        field("batch", input("witness")),
    ]);
    let objective = "⟨loss: F32 ∥ dx: Matrix F32 b*c 3⟩";
    let packed = source.replace("window → reshape", "window → compact → reshape");
    let expected = "⟨loss: 1518, dx: [[0, 4, 6], [0, 10, 12], [0, 16, 18], [0, 22, 24], [0, 28, 30], [0, 34, 36]]⟩";
    for source in [source, &packed] {
        let forward = Program::parse(source).unwrap();
        let grouped = forward.group_inputs(&schema).unwrap();
        let gradients = grouped.gradients("result", &[&["weights"]]).unwrap();
        let result = gradients.run_f32(&grouped_input(6, 3)).unwrap();
        assert_eq!(result.loss, 1518.);
        let explicit = Program::parse(
            &source
                .replace("→ F32\n", &format!("→ {objective}\n"))
                .replace(
                    "  sum (flat²)",
                    "  loss ← sum (flat²)\n  ⟨loss: loss ∥ dx: grad(loss,x)⟩",
                ),
        )
        .unwrap();
        assert_eq!(explicit.run_f32(&flat_data, "c=3").unwrap(), expected);
        assert!(
            explicit
                .inspect_f32(&flat_data, "c=3")
                .unwrap()
                .ends_with(expected)
        );
        assert_eq!(
            result.gradients,
            record(vec![field(
                "weights",
                tensor(
                    &[6, 3],
                    &data
                        .iter()
                        .enumerate()
                        .map(|(i, x)| if i % 3 == 0 { 0. } else { x * 2. })
                        .collect::<Vec<_>>(),
                ),
            )])
        );
        assert_eq!(
            grouped.run_f32(&grouped_input(6, 3)).unwrap(),
            format!("⟨result: {}⟩", result.loss)
        );
        assert!(
            grouped
                .run_f32(&grouped_input(5, 3))
                .unwrap_err()
                .to_string()
                .contains("not divisible by 3")
        );
        assert!(
            grouped
                .run_f32(&grouped_input(0, 0))
                .unwrap_err()
                .to_string()
                .contains("ambiguous extent")
        );
    }
}

#[test]
fn rejects_invalid_schema_and_values() {
    let program = Program::parse(TWO_BLOCKS).unwrap();
    for (schema, expected) in [
        (InputGroup::Record(vec![]), "no field"),
        (
            InputGroup::Record(vec![field("x", input("unknown"))]),
            "unknown entry",
        ),
        (
            InputGroup::Record(vec![field("x", input("x")), field("y", input("x"))]),
            "already mapped",
        ),
        (
            InputGroup::Record(vec![field("x", input("x")), field("x", input("w1"))]),
            "duplicate group field",
        ),
    ] {
        let Err(error) = program.group_inputs(&schema) else {
            panic!("accepted an invalid schema");
        };
        assert!(error.to_string().contains(expected), "{error}");
    }
    let grouped = program.group_inputs(&blocks()).unwrap();
    let first = record(vec![field("weight", tensor(&[2, 3], &[0.; 6]))]);
    let second = record(vec![field("weight", tensor(&[3, 1], &[0.; 3]))]);
    let values = vec![
        field("first", first),
        field("second", second),
        field("x", tensor(&[1, 2], &[0.; 2])),
    ];
    let reject = |change, expected: &str| {
        let error = grouped.run_f32(&record(change)).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    };
    reject(values[..2].to_vec(), "missing field x");
    let mut bad = values.clone();
    bad.push(field("unused", tensor(&[1], &[0.])));
    reject(bad, "extra field unused");
    let mut bad = values.clone();
    bad.push(values[0].clone());
    reject(bad, "duplicate field first");
    let mut bad = values.clone();
    bad[0].1 = record(vec![field("weight", tensor(&[3, 2], &[0.; 6]))]);
    reject(bad, "extent n is 3, expected 2");
    let mut bad = values.clone();
    bad[0].1 = record(vec![field("weight", tensor(&[6], &[0.; 6]))]);
    reject(bad, "expected rank 2");
    let mut bad = values;
    bad[0].1 = record(vec![field("weight", tensor(&[2, 3], &[0.; 5]))]);
    reject(bad, "incompatible with 5 elements");
}

#[test]
fn selected_leaves_keep_precision_and_distinguish_equal_inputs() {
    let program = Program::parse(
        "f : Vec Real 1 × Vec Real 1 × Vec Real 1 → Real
f(x,y,z) ←
  alias ← x
  sum (x + alias + y)",
    )
    .unwrap();
    let group = InputGroup::Record(vec![
        field("unused", input("z")),
        field("right", input("y")),
        field("left", input("x")),
    ]);
    let grouped = program.group_inputs(&group).unwrap();
    let same = tensor(&[1], &[1.000_000_000_000_001]);
    let value = record(vec![
        field("left", same.clone()),
        field("unused", same.clone()),
        field("right", same),
    ]);
    let request = grouped
        .gradients("result", &[&["left"], &["right"], &["unused"]])
        .unwrap();
    let slots = request.optimizer_slots();
    assert_eq!(
        slots.iter().map(|slot| slot.input).collect::<Vec<_>>(),
        [2, 1, 0]
    );
    assert_eq!(slots[0].path, ["unused"]);
    let result = request.run_real(&value).unwrap();
    assert_eq!(
        result.gradients,
        record(vec![
            field("unused", tensor(&[1], &[0.])),
            field("right", tensor(&[1], &[1.])),
            field("left", tensor(&[1], &[2.])),
        ])
    );
    let x = 1.000_000_000_000_001_f64;
    assert_eq!(result.loss, x + x + x);
    assert!(grouped.gradients("result", &[]).is_err());
    assert!(grouped.gradients("result", &[&["missing"]]).is_err());
    assert!(grouped.gradients("result", &[&[], &["left"]]).is_err());
}

#[test]
fn grouped_gradient_of_offset_broadcast_scatter_and_map_diagnostic() {
    let program = Program::parse(
        "f : Matrix Real 2 3 × Vec Real q → Real
f(x,y) ←
  view ← x → sliceAxis 1 1 3 → transpose
  sum (view × y)",
    )
    .unwrap();
    let group = InputGroup::Record(vec![field("matrix", input("x")), field("bias", input("y"))]);
    let grouped = program.group_inputs(&group).unwrap();
    let matrix = tensor(&[2, 3], &[1., 2., 3., 4., 5., 6.]);
    let value = record(vec![
        field("matrix", matrix.clone()),
        field("bias", tensor(&[1], &[2.])),
    ]);
    let request = grouped.gradients("result", &[&[]]).unwrap();
    let result = request.run_real(&value).unwrap();
    assert_eq!(result.loss, 32.);
    assert_eq!(
        result.gradients,
        record(vec![
            field("matrix", tensor(&[2, 3], &[0., 2., 2., 0., 2., 2.])),
            field("bias", tensor(&[1], &[16.])),
        ]),
    );
    let bad = record(vec![
        field("matrix", matrix),
        field("bias", tensor(&[3], &[1., 2., 3.])),
    ]);
    let failure = request.run_real(&bad).err().unwrap();
    assert_eq!(failure.class, tessera::FailureClass::Bounds);
    assert!(failure.message.contains("broadcast mismatch"));

    let program = Program::parse(
        "f : Matrix Real 2 3 → Real
f(x) ← sum (mapRows(sum,x))",
    )
    .unwrap();
    let group = InputGroup::Record(vec![field("matrix", input("x"))]);
    let grouped = program.group_inputs(&group).unwrap();
    let failure = grouped.gradients("result", &[&[]]).err().unwrap();
    assert!(
        failure
            .message
            .contains("grad is not supported in programs using map or mapRows")
    );
}

#[test]
fn grouped_backward_preserves_checked_failure() {
    let program = Program::parse("f : Vec Real 1 → Real\nf(x) ← sum (x → abs)").unwrap();
    let explicit =
        Program::parse("f : Vec Real 1 → Vec Real 1\nf(x) ← grad(sum (x → abs),x)").unwrap();
    let group = InputGroup::Record(vec![field("weight", input("x"))]);
    let grouped = program.group_inputs(&group).unwrap();
    let value = record(vec![field("weight", tensor(&[1], &[0.]))]);
    let error = grouped
        .gradients("result", &[&[]])
        .unwrap()
        .run_real(&value)
        .unwrap_err();
    let expected = explicit
        .run_real_with_failure(&[0.], "", false)
        .unwrap_err();
    assert_eq!(error.class, expected.class);
    assert_eq!(error.operation, expected.operation);
    assert_eq!(error.message, expected.message);
}

#[test]
fn ties_are_explicit_canonical_and_share_one_optimizer_slot() {
    let program = Program::parse(
        "f : Vec Real n × Vec Real n × Vec Real n → Real
f(a,b,c) ←
  alias ← a
  sum (a + alias + b + c)",
    )
    .unwrap();
    let schema = InputGroup::Record(vec![
        field("independent", input("c")),
        field(
            "primary",
            InputGroup::Record(vec![field("weight", input("b"))]),
        ),
        field("alias", input("a")),
    ]);
    let a: &[&str] = &["alias"];
    let b: &[&str] = &["primary", "weight"];
    let c: &[&str] = &["independent"];
    let group = program
        .group_inputs_with_ties(&schema, &[ParameterTie { paths: &[a, b] }])
        .unwrap();
    // Two distinct logical weights start as the same strided view of one owner.
    let x = 1.000_000_000_000_001_f64;
    let backing = std::sync::Arc::new(vec![9., x, 8., 2.]);
    let weight = ArrayView::from_owner(backing, 1, vec![2], vec![2]).unwrap();
    let inputs = [weight.clone(), weight.clone(), weight.clone()];
    let request = group.gradients("result", &[a, c, b]).unwrap();
    assert_eq!(
        request
            .optimizer_slots()
            .iter()
            .map(|slot| slot.input)
            .collect::<Vec<_>>(),
        [2, 1],
    );
    let result = request.run_real_views(&inputs).unwrap();
    assert_eq!(
        result.gradients,
        record(vec![
            field("independent", tensor(&[2], &[1., 1.])),
            field(
                "primary",
                record(vec![field("weight", tensor(&[2], &[3., 3.]))])
            ),
        ]),
    );
    let alias_only = group
        .gradients("result", &[a])
        .unwrap()
        .run_real_views(&inputs)
        .unwrap();
    assert_eq!(
        alias_only.gradients.project(b),
        Some(&tensor(&[2], &[3., 3.]))
    );
    let independent = program
        .group_inputs(&schema)
        .unwrap()
        .gradients("result", &[a, b, c])
        .unwrap()
        .run_real_views(&inputs)
        .unwrap();
    assert_eq!(
        independent.gradients.project(a),
        Some(&tensor(&[2], &[2., 2.]))
    );
    assert_eq!(
        independent.gradients.project(b),
        Some(&tensor(&[2], &[1., 1.]))
    );

    let options = AdamWOptions::<f64>::default();
    let mut optimizer = request.adamw_real_views(&inputs, options).unwrap();
    let old = optimizer.weight_views().cloned().collect::<Vec<_>>();
    assert!(old[0].shares_storage(&old[1]));
    let mut restored = request.adamw_real_views(&inputs, options).unwrap();
    let batch = record(vec![]);
    assert_eq!(optimizer.step(&batch).unwrap(), result.loss);
    assert_eq!(optimizer.step_count(), 1);
    let moments = optimizer.moments().collect::<Vec<_>>();
    assert_eq!(moments[0].0, &[1. - options.beta1; 2]);
    assert_eq!(moments[1].0, &[(1. - options.beta1) * 3.; 2]);
    assert_eq!(old[0].iter().copied().collect::<Vec<_>>(), [x, 2.]);
    assert!(
        optimizer
            .weight_views()
            .all(|new| !new.shares_storage(&old[0]))
    );
    {
        let mut distinct = optimizer.weight_views();
        assert!(
            !distinct
                .next()
                .unwrap()
                .shares_storage(distinct.next().unwrap())
        );
    }
    let checkpoint = serde_json::to_vec(&optimizer.checkpoint()).unwrap();
    restored
        .restore(&serde_json::from_slice(&checkpoint).unwrap())
        .unwrap();
    assert_eq!(
        optimizer.step(&batch).unwrap(),
        restored.step(&batch).unwrap()
    );
    assert_eq!(optimizer.checkpoint(), restored.checkpoint());
    let untied = program.group_inputs(&schema).unwrap();
    let mut other = untied
        .gradients("result", &[&[]])
        .unwrap()
        .adamw_real_views(&inputs, options)
        .unwrap();
    assert!(other.restore(&optimizer.checkpoint()).is_err());
}

#[test]
fn rejects_invalid_ties_without_inferring_ties_from_values() {
    let program =
        Program::parse("f : Vec F32 n × Vec F32 m → F32\nf(a,b) ← sum a + sum b").unwrap();
    let schema = InputGroup::Record(vec![field("a", input("a")), field("b", input("b"))]);
    let a: &[&str] = &["a"];
    let b: &[&str] = &["b"];
    for paths in [&[a][..], &[a, a], &[a, &["missing"]], &[a, &[]]] {
        assert!(
            program
                .group_inputs_with_ties(&schema, &[ParameterTie { paths }])
                .is_err()
        );
    }
    let ties = [ParameterTie { paths: &[a, b] }];
    let static_shape =
        Program::parse("f : Vec F32 1 × Vec F32 2 → F32\nf(a,b) ← sum a + sum b").unwrap();
    assert!(static_shape.group_inputs_with_ties(&schema, &ties).is_err());
    let group = program.group_inputs_with_ties(&schema, &ties).unwrap();
    for value in [tensor(&[2], &[0., 1.]), tensor(&[1], &[-0.])] {
        let error = group
            .run_f32(&record(vec![
                field("a", tensor(&[1], &[0.])),
                field("b", value),
            ]))
            .unwrap_err();
        assert!(error.to_string().contains("tied inputs"));
    }
}

#[test]
fn tied_f32_contributions_follow_reverse_order_at_input_precision() {
    let program = Program::parse(
        "f : Vec F32 1 × Vec F32 1 × Vec F32 1 × Vec F32 1 → F32
f(a,b,pos,neg) ←
  x ← sum (a * pos)
  y ← sum (a * neg)
  z ← sum b
  x + y + z",
    )
    .unwrap();
    let schema = InputGroup::Record(
        ["a", "b", "pos", "neg"]
            .map(|name| field(name, input(name)))
            .into(),
    );
    let value = record(vec![
        field("a", tensor(&[1], &[0.])),
        field("b", tensor(&[1], &[0.])),
        field("pos", tensor(&[1], &[33_554_432.])),
        field("neg", tensor(&[1], &[-33_554_432.])),
    ]);
    let group = program
        .group_inputs_with_ties(
            &schema,
            &[ParameterTie {
                paths: &[&["a"], &["b"]],
            }],
        )
        .unwrap();
    let result = group
        .gradients("result", &[&["a"]])
        .unwrap()
        .run_f32(&value)
        .unwrap();
    // Reverse visits +1, -2^25, +2^25. Reducing each input separately,
    // or summing those contributions in f64, would incorrectly return 1.
    assert_eq!(
        result.gradients,
        record(vec![field("a", tensor(&[1], &[0.]))])
    );
}

#[test]
fn failed_adamw_step_with_finite_gradient_does_not_publish_earlier_slots() {
    let program = Program::parse(
        "f : Vec F32 1 × Vec F32 1 × Vec F32 1 → F32
f(a,b,scale) ← sum (a + b * scale)",
    )
    .unwrap();
    let schema = InputGroup::Record(vec![
        field("a", input("a")),
        field("b", input("b")),
        field("scale", input("scale")),
    ]);
    let initial = record(vec![
        field("a", tensor(&[1], &[0.])),
        field("b", tensor(&[1], &[0.])),
        field("scale", tensor(&[1], &[1.])),
    ]);
    let group = program.group_inputs(&schema).unwrap();
    let request = group.gradients("result", &[&["a"], &["b"]]).unwrap();
    let mut optimizer = request
        .adamw_f32(&initial, AdamWOptions::<f32>::default())
        .unwrap();
    let original = optimizer.checkpoint();
    let batch = |scale| record(vec![field("scale", tensor(&[1], &[scale]))]);
    let error = optimizer.step(&batch(f32::MAX)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("non-finite AdamW update at b element 0"),
        "{error}"
    );
    assert_eq!(optimizer.checkpoint(), original);
    assert_eq!(optimizer.step(&batch(1.)).unwrap(), 0.);
    assert_eq!(optimizer.step_count(), 1);
}

const DECODER: &str = include_str!("../examples/decoder.tes");
const WEIGHTS: [(&str, &str, &[usize]); 13] = [
    ("emb", "de", &[3, 2]),
    ("pos", "dp", &[2, 2]),
    ("q1", "dq1", &[2, 16]),
    ("k1", "dk1", &[2, 16]),
    ("v1", "dv1", &[2, 16]),
    ("o1", "do1", &[16, 2]),
    ("q2", "dq2", &[2, 16]),
    ("k2", "dk2", &[2, 16]),
    ("v2", "dv2", &[2, 16]),
    ("o2", "do2", &[16, 2]),
    ("up", "dup", &[2, 3]),
    ("down", "ddown", &[3, 2]),
    ("out", "dout", &[2, 3]),
];

fn decoder_record(weights: &[f32]) -> ArrayRecord<f32> {
    let mut offset = 0;
    let mut leaf = |i: usize| {
        let (name, _, shape) = WEIGHTS[i];
        let end = offset + shape.iter().product::<usize>();
        let result = field(name, tensor(shape, &weights[offset..end]));
        offset = end;
        result
    };
    record(vec![
        field(
            "batch",
            record(vec![
                field("tokens", tensor(&[2], &[0., 1.])),
                field("labels", tensor(&[2], &[1., 2.])),
            ]),
        ),
        field(
            "weights",
            record(vec![
                leaf(0),
                leaf(1),
                field("head1", record((2..6).map(&mut leaf).collect())),
                field("head2", record((6..10).map(&mut leaf).collect())),
                leaf(10),
                leaf(11),
                leaf(12),
            ]),
        ),
    ])
}

fn decoder_schema() -> InputGroup {
    let leaf = |i: usize| field(WEIGHTS[i].0, input(WEIGHTS[i].0));
    InputGroup::Record(vec![
        field(
            "batch",
            InputGroup::Record(vec![
                field("tokens", input("tokens")),
                field("labels", input("labels")),
            ]),
        ),
        field(
            "weights",
            InputGroup::Record(vec![
                leaf(0),
                leaf(1),
                field("head1", InputGroup::Record((2..6).map(leaf).collect())),
                field("head2", InputGroup::Record((6..10).map(leaf).collect())),
                leaf(10),
                leaf(11),
                leaf(12),
            ]),
        ),
    ])
}

fn json_values(tensor: &serde_json::Value, output: &mut Vec<f32>) {
    if let Some(items) = tensor.as_array() {
        for item in items {
            json_values(item, output);
        }
    } else {
        output.push(tensor.as_f64().unwrap() as f32);
    }
}

// A flat CPU AdamW oracle for adapter parity. Stage the entire update so
// failure can be injected after earlier elements have already been visited.
#[derive(Clone)]
struct FlatState {
    weights: Vec<f32>,
    first: Vec<f32>,
    second: Vec<f32>,
    step: i32,
}

impl FlatState {
    fn update(&mut self, gradient: &[f32]) -> Result<(), usize> {
        assert_eq!(self.weights.len(), gradient.len());
        let mut next = self.clone();
        next.step += 1;
        let beta1 = 0.9_f32;
        let beta2 = 0.999_f32;
        let first_correction = 1. - beta1.powi(next.step);
        let second_correction = 1. - beta2.powi(next.step);
        for (i, &g) in gradient.iter().enumerate() {
            next.first[i] = beta1 * self.first[i] + (1. - beta1) * g;
            next.second[i] = beta2 * self.second[i] + (1. - beta2) * g * g;
            let update = (next.first[i] / first_correction)
                / ((next.second[i] / second_correction).sqrt() + 1e-8);
            next.weights[i] -= 0.01 * (update + 0.01 * self.weights[i]);
            if ![next.first[i], next.second[i], next.weights[i]]
                .into_iter()
                .all(f32::is_finite)
            {
                return Err(i);
            }
        }
        *self = next;
        Ok(())
    }
}

fn compare_state(flat: &FlatState, grouped: &GroupedAdamW<'_, '_, f32>) {
    assert_eq!(flat.step, grouped.step_count());
    assert_eq!(
        flat.weights,
        grouped
            .weight_views()
            .flat_map(|v| v.iter().copied())
            .collect::<Vec<_>>()
    );
    let (first, second): (Vec<_>, Vec<_>) = grouped.moments().unzip();
    assert_eq!(flat.first, first.concat());
    assert_eq!(flat.second, second.concat());
}

fn replace_last_gradient(value: &mut ArrayRecord<f32>, replacement: f32) {
    match value {
        ArrayRecord::Record(fields) => {
            replace_last_gradient(&mut fields.last_mut().unwrap().1, replacement)
        }
        ArrayRecord::Tensor(leaf) => *leaf.values.last_mut().unwrap() = replacement,
    }
}

#[test]
fn decoder_gradients_match_explicit_record_through_checkpoint_and_rollback() {
    let explicit = Program::parse(DECODER).unwrap();
    let (signature, body) = DECODER.split_once('\n').unwrap();
    let signature = signature.split_once('→').unwrap().0;
    let forward = body.split_once("  ⟨").unwrap().0;
    let program = Program::parse(&format!("{signature}→ F32\n{forward}  loss")).unwrap();
    let grouped = program.group_inputs(&decoder_schema()).unwrap();
    let request = grouped.gradients("result", &[&["weights"]]).unwrap();
    let tied_ids = [ParameterTie {
        paths: &[&["batch", "tokens"], &["batch", "labels"]],
    }];
    let Err(error) = program.group_inputs_with_ties(&decoder_schema(), &tied_ids) else {
        panic!("tied discrete ID inputs");
    };
    assert!(error.to_string().contains("discrete ID"));
    for id in ["tokens", "labels"] {
        let Err(error) = grouped.gradients("result", &[&["batch", id]]) else {
            panic!("accepted a discrete ID input");
        };
        assert!(error.to_string().contains("discrete ID"));
    }
    let count = WEIGHTS
        .iter()
        .map(|(_, _, shape)| shape.iter().product::<usize>())
        .sum();
    let mut flat = FlatState {
        weights: (0..count)
            .map(|i| ((i * 37 % 101) as f32 - 50.) / 100.)
            .collect(),
        first: vec![0.; count],
        second: vec![0.; count],
        step: 0,
    };
    let initial = decoder_record(&flat.weights);
    let options = AdamWOptions {
        learning_rate: 0.01,
        ..AdamWOptions::<f32>::default()
    };
    let mut nested = request.adamw_f32(&initial, options).unwrap();
    let batch = record(vec![field(
        "batch",
        initial.project(&["batch"]).unwrap().clone(),
    )]);
    let gradients = |flat: &FlatState| {
        let mut input = vec![0., 1., 1., 2.];
        input.extend_from_slice(&flat.weights);
        let expected = explicit
            .run_array_json(&serde_json::json!(input), "t=2,v=3,d=2,f=3", false)
            .unwrap();
        let expected = expected["fields"].as_array().unwrap();
        let actual = request.run_f32(&decoder_record(&flat.weights)).unwrap();
        let slots = request.optimizer_slots();
        assert_eq!(slots.len(), expected.len());
        let mut flat_gradient = Vec::new();
        for (i, (slot, output)) in slots.iter().zip(expected).enumerate() {
            let (name, explicit_name, shape) = WEIGHTS[i];
            assert_eq!(slot.input, i + 2);
            assert_eq!(slot.path.last().unwrap(), name);
            assert_eq!(output[0], explicit_name);
            let path: Vec<_> = slot.path.iter().map(String::as_str).collect();
            let Some(ArrayRecord::Tensor(tensor)) = actual.gradients.project(&path) else {
                panic!("missing gradient at {:?}", slot.path);
            };
            assert_eq!(tensor.shape, shape);
            let start = flat_gradient.len();
            json_values(&output[1], &mut flat_gradient);
            assert_eq!(tensor.values, flat_gradient[start..]);
        }
        (flat_gradient, actual)
    };

    let (flat_grad, grouped) = gradients(&flat);
    assert!(flat_grad.iter().any(|g| *g != 0.));
    flat.update(&flat_grad).unwrap();
    assert_eq!(nested.step(&batch).unwrap(), grouped.loss);
    compare_state(&flat, &nested);
    let checkpoint = nested.checkpoint();
    let encoded = serde_json::to_vec(&checkpoint).unwrap();
    let mut restored = request.adamw_f32(&initial, options).unwrap();
    restored
        .restore(&serde_json::from_slice(&encoded).unwrap())
        .unwrap();
    compare_state(&flat, &restored);

    let (mut flat_grad, mut grouped) = gradients(&flat);
    let last = flat_grad.len() - 1;
    flat_grad[last] = f32::MAX;
    replace_last_gradient(&mut grouped.gradients, f32::MAX);
    assert_eq!(flat.update(&flat_grad), Err(last));
    let error = restored.apply_gradients(&grouped.gradients).unwrap_err();
    assert!(
        error.to_string().contains("weights.out element 5"),
        "{error}"
    );
    compare_state(&flat, &restored);
    assert_eq!(restored.checkpoint(), checkpoint);
    assert_eq!(nested.checkpoint(), checkpoint);

    let mut corrupted: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    corrupted["slots"][12]["second"][5] = serde_json::json!(f32::NAN.to_bits());
    assert!(
        restored
            .restore(&serde_json::from_value(corrupted).unwrap())
            .is_err()
    );
    assert_eq!(restored.checkpoint(), checkpoint);
    let bad_batch = record(vec![field(
        "batch",
        record(vec![
            field("tokens", tensor(&[2], &[0., 3.])),
            field("labels", tensor(&[2], &[1., 2.])),
        ]),
    )]);
    assert!(restored.step(&bad_batch).is_err());
    assert_eq!(restored.checkpoint(), checkpoint);
    let (flat_grad, grouped) = gradients(&flat);
    flat.update(&flat_grad).unwrap();
    assert_eq!(restored.step(&batch).unwrap(), grouped.loss);
    assert_eq!(nested.step(&batch).unwrap(), grouped.loss);
    assert_eq!(restored.checkpoint(), nested.checkpoint());
    compare_state(&flat, &restored);
    assert_eq!(restored.step_count(), 2);
}
