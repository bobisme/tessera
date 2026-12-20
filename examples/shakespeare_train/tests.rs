use super::*;
use model::{Batch, CONTEXT, FLAT, PREDICTIONS, ROWS, Row};
use serde_json::json;
use tessera::{
    array_view::ArrayView,
    composite::{ArrayRecord, Program},
    random::{FloatDistribution, Label, WindowSampler},
};

#[test]
fn training_rejects_unverified_corpus_files_at_the_read_boundary() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tinyshakespeare.txt");
    std::fs::write(&path, b"different edition").unwrap();
    let corpus = CorpusProgram::new().unwrap();
    let reject = || match corpus.load(&path) {
        Ok(_) => panic!("unverified corpus admitted"),
        Err(error) => error.to_string(),
    };
    assert!(reject().contains("WrongEdition"));
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(1_115_395)
        .unwrap();
    let failure = reject();
    assert!(failure.contains("LimitExceeded"), "{failure}");
}

fn fixture(length: usize) -> Vec<usize> {
    (0..length).map(|i| (i * 37 + i / 11) % 5).collect()
}

fn batch(root: &Key, train: &[usize], step: u64) -> Batch {
    let sampler = WindowSampler::V1 {
        key: root.clone(),
        corpus_len: train.len() as u64,
        window_len: (CONTEXT + 1) as u64,
    };
    let offsets: [usize; ROWS] = sampler
        .offsets((0..ROWS as u64).map(|row| (step, row)))
        .unwrap()
        .map(|offset| offset.unwrap() as usize)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let rows = std::array::from_fn(|i| {
        let offset: usize = offsets[i];
        Row::shifted(&train[offset..=offset + CONTEXT])
    });
    Batch { offsets, rows }
}

#[test]
fn all_standard_gradients_match_flat_adapter_in_parameter_order() {
    let model = Model::new(Shape::standard(65)).unwrap();
    let root = Key::new(73);
    let inputs = model.initial(&root).unwrap();
    let train = (0..600).map(|i| (i * 19 + i / 7) % 65).collect::<Vec<_>>();
    compare_flat_gradients(&model, inputs, &batch(&root, &train, 17));
}

#[test]
#[ignore = "requires Python 3 to produce the independent driver inputs"]
fn flat_adapter_parity_with_imported_python_weights_and_windows() {
    use std::process::Command;

    let python = r"
import json
from batched import initial, shapes, windows_from_offsets
train = [(i * 19 + i // 7) % 65 for i in range(600)]
offsets = [17, 53, 211, 534]
print(json.dumps([shapes(65), initial(65), windows_from_offsets(train, offsets)]))
";
    let output = Command::new("python3")
        .args(["-B", "-c", python])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    type Imported = (Vec<[usize; 2]>, Vec<Vec<f32>>, [Vec<usize>; ROWS]);
    let (shapes, weights, windows): Imported = serde_json::from_slice(&output.stdout).unwrap();
    let model = Model::new(Shape::standard(65)).unwrap();
    assert_eq!(
        shapes,
        model
            .shape
            .parameters()
            .into_iter()
            .map(|(_, shape)| shape)
            .collect::<Vec<_>>(),
    );
    let mut inputs =
        vec![ArrayView::from_vec(vec![PREDICTIONS], vec![0.; PREDICTIONS]).unwrap(); 3];
    for (shape, values) in shapes.into_iter().zip(weights) {
        inputs.push(ArrayView::from_vec(shape.to_vec(), values).unwrap());
    }
    let batch = Batch {
        offsets: [17, 53, 211, 534],
        rows: windows.each_ref().map(|window| Row::shifted(window)),
    };
    compare_flat_gradients(&model, inputs, &batch);
}

fn compare_flat_gradients(model: &Model, mut inputs: Vec<ArrayView<f32>>, batch: &Batch) {
    let schema = model.loss.group_inputs(&model.schema()).unwrap();
    let grouped = schema.gradients("result", &[&["weights"]]).unwrap();
    let batch = batch.inputs().unwrap();
    for (i, name) in ["tokens", "labels", "positions"].into_iter().enumerate() {
        let Some(ArrayRecord::Tensor(tensor)) = batch.project(&["batch", name]) else {
            panic!("missing {name}");
        };
        inputs[i] = ArrayView::from_vec(tensor.shape.clone(), tensor.values.clone()).unwrap();
    }
    let parameters = model.shape.parameters();
    let slots = grouped.optimizer_slots();
    assert_eq!(parameters.len(), 39);
    assert_eq!(slots.len(), 39);
    assert_eq!(
        inputs.iter().skip(3).map(|v| v.len()).sum::<usize>(),
        1_098_240,
    );
    let actual = grouped.run_f32_views(&inputs).unwrap();
    let flat_inputs = inputs
        .iter()
        .flat_map(|v| v.iter().copied())
        .collect::<Vec<_>>();
    let expected = Program::parse(FLAT)
        .unwrap()
        .f32_output_views(&flat_inputs, &model.shape.dimensions(ROWS))
        .unwrap();
    assert_eq!(expected.len(), slots.len());
    let mut nonzero = false;
    for (i, ((name, shape), slot)) in parameters.iter().zip(slots).enumerate() {
        assert_eq!(slot.input, 3 + i);
        assert_eq!(slot.path, ["weights", name]);
        let Some(ArrayRecord::Tensor(tensor)) = actual.gradients.project(&["weights", name]) else {
            panic!("missing gradient for {name}");
        };
        assert_eq!(tensor.shape, *shape);
        assert_eq!(expected[i].name, format!("d{name}"));
        assert_eq!(expected[i].view.shape(), *shape);
        assert!(tensor.values.iter().eq(expected[i].view.iter()), "{name}");
        nonzero |= tensor.values.iter().any(|&x| x != 0.);
    }
    assert!(nonzero);
}

#[test]
fn cpu_resume_preserves_loss_weights_moments_steps_and_generation() {
    let root = Key::new(9001);
    let shape = Shape::small(5);
    let model = Model::new(shape).unwrap();
    let train = fixture(750);
    let recipe = || Recipe::new("test fixture", "abcde", shape, train.len(), &root);
    let group = model.loss.group_inputs(&model.schema()).unwrap();
    let request = group.gradients("result", &[&["weights"]]).unwrap();
    let initial = model.initial(&root).unwrap();
    let optimizer = || request.adamw_f32_views(&initial, OPTIMIZER).unwrap();
    let mut uninterrupted = optimizer();
    let first = batch(&root, &train, 0);
    assert_ne!(first.offsets, batch(&root, &train, 1).offsets);
    uninterrupted.step(&first.inputs().unwrap()).unwrap();
    let checkpoint = Checkpoint::capture(recipe(), &uninterrupted);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkpoint.json");
    save(&path, &checkpoint).unwrap();
    let read: Checkpoint =
        serde_json::from_reader(BufReader::new(File::open(path).unwrap())).unwrap();
    assert_eq!(read, checkpoint);
    let mut resumed = optimizer();
    read.restore(&recipe(), &mut resumed).unwrap();
    let other_root = Key::new(42);
    let original = Checkpoint::capture(recipe(), &resumed);
    let encoded = serde_json::to_value(&original).unwrap();
    let incompatible = [
        ("/recipe/version", json!(2)),
        ("/recipe/corpus", json!("different edition")),
        ("/recipe/alphabet", json!("edcba")),
        ("/recipe/shape/width", json!(4)),
        ("/recipe/sampler/window_len", json!(32)),
        ("/recipe/sampler/key", json!(other_root)),
        ("/recipe/generation", json!("greedy")),
        ("/recipe/numerical_policy", json!("tf32")),
        ("/recipe/build", json!("different build")),
        ("/recipe/optimizer/0", json!(0.002_f32.to_bits())),
        ("/next_step", json!(2)),
        ("/snapshot/slots/0/second/0", json!(f32::NAN.to_bits())),
    ];
    for (pointer, replacement) in incompatible {
        let mut value = encoded.clone();
        *value.pointer_mut(pointer).unwrap() = replacement;
        let decoded: Checkpoint = serde_json::from_value(value).unwrap();
        assert!(
            decoded.restore(&recipe(), &mut resumed).is_err(),
            "{pointer}"
        );
        assert_eq!(Checkpoint::capture(recipe(), &resumed), original);
    }
    let mut invalid = batch(&root, &train, 1);
    invalid.rows[ROWS - 1].labels[CONTEXT - 1] = shape.vocabulary;
    assert!(resumed.step(&invalid.inputs().unwrap()).is_err());
    assert_eq!(Checkpoint::capture(recipe(), &resumed), original);
    let mut gradients = request.run_f32_views(&initial).unwrap().gradients;
    let ArrayRecord::Record(weights) = &mut gradients else {
        panic!("missing weights");
    };
    let ArrayRecord::Record(fields) = &mut weights[0].1 else {
        panic!("missing parameter fields");
    };
    let ArrayRecord::Tensor(last) = &mut fields.last_mut().unwrap().1 else {
        panic!("missing output gradient");
    };
    *last.values.last_mut().unwrap() = f32::MAX;
    assert!(resumed.apply_gradients(&gradients).is_err());
    assert_eq!(Checkpoint::capture(recipe(), &resumed), original);

    let prompt = fixture(CONTEXT + 5);
    let generated = model.generate(&resumed, &root, &prompt, 4, 0.8).unwrap();
    assert_eq!(
        &generated[prompt.len()..],
        &model
            .generate(&resumed, &root, &prompt[5..], 4, 0.8)
            .unwrap()[CONTEXT..],
    );
    assert_eq!(Checkpoint::capture(recipe(), &resumed), original);
    for step in 1..=2 {
        let expected = batch(&root, &train, step);
        let inputs = expected.inputs().unwrap();
        assert_eq!(
            uninterrupted.step(&inputs).unwrap(),
            resumed.step(&inputs).unwrap(),
        );
    }
    assert_eq!(resumed.step_count(), 3);
    assert_eq!(resumed.checkpoint(), uninterrupted.checkpoint());
    assert_eq!(
        model.generate(&resumed, &root, &prompt, 4, 0.8).unwrap(),
        model
            .generate(&uninterrupted, &root, &prompt, 4, 0.8)
            .unwrap(),
    );
}

#[test]
fn uniform_logits_give_expected_validation_and_generation() {
    let root = Key::new(42);
    let model = Model::new(Shape::small(5)).unwrap();
    let group = model.loss.group_inputs(&model.schema()).unwrap();
    let request = group.gradients("result", &[&["weights"]]).unwrap();
    // Uniform logits give log(vocabulary) nats regardless of the labels.
    let initial = model
        .initial(&root)
        .unwrap()
        .iter()
        .map(|view| ArrayView::from_vec(view.shape().to_vec(), vec![0.; view.len()]).unwrap())
        .collect::<Vec<_>>();
    let optimizer = request.adamw_f32_views(&initial, OPTIMIZER).unwrap();
    let mut validation = fixture(PREDICTIONS * 2 + 70);
    assert!(
        model
            .validate(&optimizer, &validation[..PREDICTIONS])
            .is_err()
    );
    assert_eq!(
        model
            .validate(&optimizer, &validation[..=PREDICTIONS])
            .unwrap()
            .predictions,
        PREDICTIONS
    );
    // The first token of the tail is still a target of the last full block.
    validation[2 * PREDICTIONS + 1..].fill(99);
    let result = model.validate(&optimizer, &validation).unwrap();
    assert_eq!(result.predictions, 2 * PREDICTIONS);
    assert!((result.nats - 5_f64.ln()).abs() < 1e-6);
    assert!((result.perplexity - 5.).abs() < 1e-5);
    validation[2 * PREDICTIONS] = 99;
    assert!(model.validate(&optimizer, &validation).is_err());
    let uniform = |label| {
        let draw = root
            .derive(Label::Text(label))
            .prepare_float(FloatDistribution::UniformF64);
        (0..8)
            .map(|i| (draw.at(i) * 5.) as usize)
            .collect::<Vec<_>>()
    };
    let generated = model.generate(&optimizer, &root, &[0], 8, 0.8).unwrap();
    assert_eq!(generated[1..], uniform("generation".into()));
    assert_ne!(generated[1..], uniform("batch".into()));
    assert_eq!(optimizer.step_count(), 0);
}
