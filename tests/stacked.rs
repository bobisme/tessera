use tessera::modules::Project;

include!("support/typed.rs");

const INLINE: &str = include_str!("fixtures/attention/stacked.tes");
const FUNCTIONS: &str = include_str!("fixtures/attention/stacked-functions.tes");
const DIMS: &str = "t=3,v=5,d=4,f=6";

fn inputs() -> Vec<f32> {
    // The input, two blocks, and the output projection.
    let cells = 3 * 4 + 2 * (4 * 4 * 4 * 16 + 2 * 4 * 6) + 4 * 5;
    let cells = (0..cells).map(|i| ((i * 37 + 11) % 101) as f32 / 256. - 0.2);
    cells.collect()
}

fn link(source: &str) -> tessera::modules::Linked {
    Project::from_stdin(source.into()).unwrap().link().unwrap()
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
fn extracted_blocks_keep_the_inline_plan_and_results() {
    for (operation, repetitions) in [("causalSoftmax(", 8), ("1.0 + z", 2)] {
        assert_eq!(INLINE.matches(operation).count(), repetitions);
        assert_eq!(FUNCTIONS.matches(operation).count(), 1);
    }
    let inline = parse_typed(INLINE).unwrap();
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
    assert!(field(&expected, "loss")[0] > 0.);
    assert_eq!(functions.run_f32(&input, DIMS).unwrap(), expected);
    let trace = slots(&functions.inspect_f32(&input, DIMS).unwrap());
    assert_eq!(trace, slots(&inline.inspect_f32(&input, DIMS).unwrap()));
    assert_eq!(field(&expected, "logits").len(), 15);

    // The first failure is in the same step of both.
    input[0] = 1e30;
    let a = inline.run_f32(&input, DIMS).unwrap_err();
    let b = functions.run_f32(&input, DIMS).unwrap_err();
    assert!(a.contains("layerNorm"), "{a}");
    assert_eq!(a.split_once(": ").unwrap().1, b.split_once(": ").unwrap().1);
}

#[test]
fn a_tied_head_shares_forward_work() {
    let untied = link(FUNCTIONS).composite_program().unwrap();
    let tied = link(&FUNCTIONS.replace("head(a, q2, k2, v2, o2)", "head(a, q1, k1, v1, o1)"))
        .composite_program()
        .unwrap();
    let plan = tied.explain();
    assert_eq!(plan.matches("CPU forward shares call ").count(), 2);
    let mut input = inputs();
    let first_head = 3 * 4;
    let head_len = 4 * 4 * 16;
    let block_len = 4 * head_len + 2 * 4 * 6;
    for start in [first_head, first_head + block_len] {
        input.copy_within(start..start + head_len, start + head_len);
    }

    let independent = untied.run_f32(&input, DIMS).unwrap();
    let shared = tied.run_f32(&input, DIMS).unwrap();
    assert_eq!(independent, shared);
}
