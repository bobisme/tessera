use tessera::modules::Project;

include!("support/typed.rs");

const INLINE: &str = include_str!("../examples/stacked.tes");
const FUNCTIONS: &str = include_str!("../examples/stacked-functions.tes");
const DIMS: &str = "t=3,v=5,d=4,f=6";

fn inputs() -> Vec<f32> {
    // tokens, labels, embeddings, positions, two blocks, and output projection
    let mut inputs = vec![0., 3., 1., 3., 1., 4.];
    let weights = (5 + 3) * 4 + 2 * (4 * 4 * 4 * 16 + 2 * 4 * 6) + 4 * 5;
    inputs.extend((0..weights).map(|i| ((i * 37 + 11) % 101) as f32 / 256. - 0.2));
    inputs
}

fn with_loss(source: &str) -> String {
    source
        .replace("→ ⟨demb:", "→ ⟨loss: F32 ∥ demb:")
        .replace("⟨ demb:", "⟨ loss: loss ∥ demb:")
}

fn link(source: &str) -> tessera::modules::Linked {
    Project::from_stdin(with_loss(source))
        .unwrap()
        .link()
        .unwrap()
}

fn field(result: &str, name: &str) -> Vec<f32> {
    let (_, values) = result.split_once(&format!("{name}: ")).unwrap();
    values
        .split(", ")
        .take_while(|part| !part.contains(':'))
        .map(|value| value.trim_matches(['[', ']', '⟩']).parse().unwrap())
        .collect()
}

#[test]
fn extracted_blocks_keep_the_inline_plan_and_training_results() {
    for (operation, repetitions) in [("causalSoftmax(", 8), ("1.0 + z", 2)] {
        assert_eq!(INLINE.matches(operation).count(), repetitions);
        assert_eq!(FUNCTIONS.matches(operation).count(), 1);
    }
    let inline = parse_typed(&with_loss(INLINE)).unwrap();
    let linked = link(FUNCTIONS);
    let functions = linked.composite_program().unwrap();
    let slots = |text: &str| {
        text.lines()
            .filter(|line| line.trim_start().starts_with('%') && line.contains(" : "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let plan = functions.explain_linked(Some(&linked));
    assert_eq!(plan.matches(": block (").count(), 2);
    assert_eq!(plan.matches(": head (").count(), 8);
    assert_eq!(plan.matches(": feedForward (").count(), 2);
    assert!(!plan.contains("CPU forward shares"));
    assert_eq!(slots(&inline.explain()), slots(&plan));

    let mut input = inputs();
    let expected = inline.run_f32(&input, DIMS).unwrap();
    assert_eq!(expected.matches(':').count(), 40); // loss and all 39 gradients
    assert!(field(&expected, "loss")[0] > 0.);
    assert_eq!(functions.run_f32(&input, DIMS).unwrap(), expected);
    let trace = slots(&functions.inspect_f32(&input, DIMS).unwrap());
    assert_eq!(trace, slots(&inline.inspect_f32(&input, DIMS).unwrap()));
    assert!(trace.iter().any(|line| line.starts_with("%50 : F32[3, 3]")));
    assert!(
        trace
            .iter()
            .any(|line| line.starts_with("%101 : F32[3, 4]"))
    );
    assert!(
        trace
            .iter()
            .any(|line| line.starts_with("%160 : F32[3, 4]"))
    );
    assert!(
        trace
            .iter()
            .any(|line| line.starts_with("%162 : F32[3, 5]"))
    );

    input[0] = 5.;
    let a = inline.run_f32(&input, DIMS).unwrap_err();
    let b = functions.run_f32(&input, DIMS).unwrap_err();
    assert!(a.contains("token ID"), "{a}");
    assert_eq!(a.split_once(": ").unwrap().1, b.split_once(": ").unwrap().1);
}

#[test]
fn a_tied_head_accumulates_partial_gradients_and_shares_forward_work() {
    let untied = link(FUNCTIONS).composite_program().unwrap();
    let tied = link(&FUNCTIONS.replace("head(a, q2, k2, v2, o2)", "head(a, q1, k1, v1, o1)"))
        .composite_program()
        .unwrap();
    let plan = tied.explain();
    assert_eq!(plan.matches("CPU forward shares call ").count(), 2);
    let mut input = inputs();
    let first_head = 6 + (5 + 3) * 4;
    let head_len = 4 * 4 * 16;
    let block_len = 4 * head_len + 2 * 4 * 6;
    for start in [first_head, first_head + block_len] {
        input.copy_within(start..start + head_len, start + head_len);
    }

    let independent = untied.run_f32(&input, DIMS).unwrap();
    let shared = tied.run_f32(&input, DIMS).unwrap();
    assert_eq!(field(&independent, "loss"), field(&shared, "loss"));
    for block in [1, 2] {
        for weight in ["q", "k", "v", "o"] {
            let first = format!("d{weight}{block}1");
            let second = format!("d{weight}{block}2");
            let (a, b) = (field(&independent, &first), field(&independent, &second));
            let (accumulated, unused) = (field(&shared, &first), field(&shared, &second));
            assert_eq!(a.len(), 64);
            assert_eq!(a, b);
            assert!(a.iter().any(|&value| value != 0.), "{first}");
            assert_eq!(unused, vec![0.; a.len()]);
            assert_eq!(accumulated, a.iter().map(|x| 2. * x).collect::<Vec<_>>());
        }
    }
}
