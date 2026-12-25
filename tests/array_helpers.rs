use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::{ExecutionFailure, composite::Program};

include!("support/typed.rs");

const PROJECT: &str = "project : Matrix F32 k n × Matrix F32 m k → Matrix F32 m n";
const BODY: &str = "project(w,x) ← x @ w";
const IMPORT: &str = include_str!("fixtures/array-helpers/projection.tes");

fn rejected(source: &str) -> ExecutionFailure {
    Program::parse_with_failure(source)
        .err()
        .expect("expected rejection")
}

#[test]
fn local_calls_specialize_independently_and_share_operands() {
    let source = format!(
        "f : Matrix F32 2 2 × Matrix F32 3 3 → ⟨a: Matrix F32 _ _ ∥ b: Matrix F32 _ _⟩\n\
         {PROJECT}\n{BODY}\n\
         f(a,b) ← ⟨a: project(a,a) ∥ b: b → project(b)⟩"
    );
    let plan = parse_typed(&source).unwrap();
    assert!(!plan.explain().contains("CPU forward shares"));
    let input = [1., 2., 3., 4., 1., 0., 0., 0., 2., 0., 0., 0., 3.];
    assert_eq!(
        plan.run_f32(&input, "").unwrap(),
        "⟨a: [[7, 10], [15, 22]], b: [[1, 0, 0], [0, 4, 0], [0, 0, 9]]⟩"
    );
    assert!(
        plan.explain()
            .contains("a: Matrix F32 2 2 ∥ b: Matrix F32 3 3")
    );

    let source = "f : Vec F32 2 × Vec F32 3 → ⟨a: Vec F32 _ ∥ b: Vec F32 _⟩
pass : Vec F32 n → Vec F32 _
pass(x) ← x
f(a,b) ← ⟨a: pass a ∥ b: b → pass⟩";
    let plan = parse_typed(source).unwrap();
    assert_eq!(
        plan.run_f32(&[1., 2., 3., 4., 5.], "").unwrap(),
        "⟨a: [1, 2], b: [3, 4, 5]⟩"
    );
}

#[test]
fn checks_guarded_results_and_entry_shapes_with_fresh_helper_reshape_axes() {
    let source = "f : Matrix F32 m 2 → ⟨same: Matrix F32 m 2 ∥ col: Matrix F32 _ 1⟩
fixed : Matrix F32 3 2 → Matrix F32 3 2
pack : Vec F32 local → Matrix F32 local 1
fixed(x) ← x
pack(x) ← x → reshape [local,1]
f(x) ← ⟨same: fixed(x) ∥ col: pack(x → flatten)⟩";
    let plan = parse_typed(source).unwrap();
    assert_eq!(
        plan.run_f32(&[1., 2., 3., 4., 5., 6.], "").unwrap(),
        "⟨same: [[1, 2], [3, 4], [5, 6]], col: [[1], [2], [3], [4], [5], [6]]⟩"
    );
    assert!(
        plan.run_f32(&[1., 2.], "")
            .unwrap_err()
            .contains("3 conflicts with 1")
    );
    let source = "f : Matrix F32 m 2 → Matrix F32 _ 1
pack : Vec F32 local → Matrix F32 local 1
pack(x) ← x → reshape [local,1]
f(x) ← pack(x → flatten)";
    let plan = parse_typed(source).unwrap();
    assert_eq!(plan.run_f32(&[1., 2.], "").unwrap(), "⟨result: [[1], [2]]⟩");
    assert!(
        rejected(&source.replace("reshape [local,1]", "reshape [m,1]"))
            .message
            .contains("unknown helper reshape dimension m")
    );
}

#[test]
fn preserves_strict_argument_evaluation_and_repeated_reverse_contributions() {
    let source = "f : Matrix F32 2 2 → Matrix F32 2 2
project : Matrix F32 k n × Matrix F32 m k → Matrix F32 m n
project(w,x) ← x @ w
f(x) ← grad(sum project(x,x), x)";
    let plan = parse_typed(source).unwrap();
    assert_eq!(
        plan.run_f32(&[1., 2., 3., 4.], "").unwrap(),
        "⟨result: [[7, 11], [9, 13]]⟩"
    );

    let source = "f : Vec F64 2 × Vec F64 2 → Vec F64 2
first : Vec F64 n × Vec F64 n → Vec F64 n
first(x,y) ← x
f(a,b) ← first(
    a / 0,
    b / 0)";
    let plan = parse_typed(source).unwrap();
    assert!(
        plan.run_real(&[1., 2., 3., 4.], "")
            .unwrap_err()
            .contains("line 5:")
    );
    let source = source.replace(
        "first(\n    a / 0,\n    b / 0)",
        "(b / 0)\n    → first(a / 0)",
    );
    let plan = parse_typed(&source).unwrap();
    assert!(
        plan.run_real(&[1., 2., 3., 4.], "")
            .unwrap_err()
            .contains("line 4:")
    );
}

#[test]
fn validates_rank_kind_arity_rigid_dimensions_and_lexical_scope() {
    let signature = "f : Matrix F32 3 4 × Matrix F32 2 3 → Matrix F32 _ _";
    for (declaration, entry, expected) in [
        (
            PROJECT.to_owned(),
            "f(w,x) ← project(w,1)",
            "argument x expects Matrix F32 m k, got F32",
        ),
        (
            PROJECT.replace("F32", "F64"),
            "f(w,x) ← project(w,x)",
            "argument w expects Matrix F64",
        ),
        (
            PROJECT.to_owned(),
            "f(w,x) ← project(w,x,w)",
            "extra argument 3",
        ),
        (
            PROJECT.to_owned(),
            "f(w,x) ← project(w)",
            "expects 2 arguments, got 1",
        ),
        (
            PROJECT.to_owned(),
            "f(w,x) ← project(w,(x,x))",
            "argument 2 expects an array, got a product",
        ),
    ] {
        let source = format!("{signature}\n{declaration}\n{BODY}\n{entry}");
        let error = rejected(&source);
        assert!(error.message.contains(expected), "{error}");
    }
    let source = format!(
        "f : Matrix F32 u 4 × Matrix F32 2 v → Matrix F32 _ _\n{PROJECT}\n{BODY}\nf(w,x) ← project(w,x)"
    );
    assert!(rejected(&source).message.contains("u conflicts with v"));
    let source = format!("{signature}\n{PROJECT}\nproject(k,x) ← x @ k\nf(w,x) ← project(w,x)");
    assert!(rejected(&source).message.contains("dimension 'k' collides"));
    let source = format!(
        "{signature}\n{PROJECT}\nproject(w,x) ← x @ captured\nf(w,captured) ← project(w,captured)"
    );
    assert!(
        rejected(&source)
            .message
            .contains("unknown binding captured")
    );
    let source =
        format!("{signature}\n{PROJECT}\nproject(w,x) ← project(w,x)\nf(w,x) ← project(w,x)");
    assert!(rejected(&source).message.contains("f → project → project"));
    let source = format!("{signature}\n{PROJECT}\n{BODY}\nf(k,x) ← project(k,x)");
    // The helper's k is not a dimension binding in its caller.
    assert!(parse_typed(&source).is_ok());
}

fn cli(root: &Path, args: &[&str], input: &str) -> std::process::Output {
    command(
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(root)
            .args(args),
        input,
    )
}

fn command(process: &mut Command, input: &str) -> std::process::Output {
    let mut process = process
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    process.wait_with_output().unwrap()
}

#[test]
fn nested_sharing_matches_inline_cpu_gradient_and_finite_differences() {
    let source = include_str!("fixtures/array-helpers/shared-loss.tes");
    let helper = parse_typed(source).unwrap();
    let inline = parse_typed(include_str!("fixtures/array-helpers/inline-loss.tes")).unwrap();
    let plan = helper.explain();
    assert!(plan.contains("CPU forward shares call 1"), "{plan}");
    assert!(plan.contains("inside call 3"), "{plan}");
    assert_eq!(plan.matches("CPU forward reuses %").count(), 3, "{plan}");
    let input = [1., 2., 3., 4.];
    let expected = inline.real_outputs(&input, "").unwrap();
    assert_eq!(helper.real_outputs(&input, "").unwrap(), expected);
    assert_eq!(expected[1].values, [6., 14., 10., 18.]);
    assert_eq!(
        helper.inspect_real(&input, "").unwrap(),
        inline.inspect_real(&input, "").unwrap()
    );
    for (i, &gradient) in expected[1].values.iter().enumerate() {
        let delta = 1e-5;
        let mut plus = input;
        let mut minus = input;
        plus[i] += delta;
        minus[i] -= delta;
        let high = helper.real_outputs(&plus, "").unwrap()[0].values[0];
        let low = helper.real_outputs(&minus, "").unwrap()[0].values[0];
        assert!(((high - low) / (2. * delta) - gradient).abs() < 1e-8);
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("score.tes"), source).unwrap();
    let build = cli(
        root,
        &["build", "--backend", "rust", "score.tes", "-o", "kernel"],
        "",
    );
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let output = command(&mut Command::new(root.join("kernel")), "1 2 3 4");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        str::from_utf8(&output.stdout).unwrap().trim(),
        inline.run_real(&input, "").unwrap()
    );
}

#[test]
fn budgeted_sharing_retains_one_backing_allocation_for_the_shared_copy() {
    let plan = parse_typed(include_str!("fixtures/array-helpers/shared-view.tes")).unwrap();
    // The input and the logical row-major copy each require 48 bytes.
    let budget = tessera::memory::Budget::new(96);
    assert_eq!(
        plan.run_int_budgeted(&[1, 2, 3, 4, 5, 6], "", &budget)
            .unwrap(),
        "⟨a: [1, 4, 2, 5, 3, 6], b: [1, 4, 2, 5, 3, 6]⟩"
    );
    assert_eq!(budget.report().host.peak, 96);
    assert_eq!(budget.report().host.live, 0);
}

#[test]
fn sharing_uses_resolved_definitions_and_ordered_argument_slots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (file, op) in [("left.tes", "-"), ("right.tes", "+")] {
        std::fs::write(
            root.join(file),
            format!("pub mix(a,b) : Vec F64 n × Vec F64 n → Vec F64 n ← a {op} b\n"),
        )
        .unwrap();
    }
    std::fs::write(
        root.join("app.tes"),
        "use left as l
use left (mix as again)
use right as r
pub main(x,y) : Vec F64 1 × Vec F64 1 → ⟨a: Vec F64 1 ∥ b: Vec F64 1 ∥ c: Vec F64 1 ∥ d: Vec F64 1⟩ ←
  ⟨a: l.mix(x,y) ∥ b: again(x,y) ∥ c: r.mix(x,y) ∥ d: l.mix(y,x)⟩\n",
    ).unwrap();
    let output = cli(root, &["plan", "app.tes"], "");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan = str::from_utf8(&output.stdout).unwrap();
    assert!(plan.contains("left.tes:1: mix (%0, %1)"), "{plan}");
    assert!(plan.contains("right.tes:1: mix (%0, %1)"), "{plan}");
    assert!(plan.contains("left.tes:1: mix (%1, %0)"), "{plan}");
    assert!(plan.contains("app.tes:5 bytes"), "{plan}");
    assert_eq!(
        plan.matches("CPU forward shares call 1").count(),
        1,
        "{plan}"
    );
    let output = cli(root, &["run", "app.tes"], "3 1");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        str::from_utf8(&output.stdout).unwrap().trim(),
        "⟨a: [2], b: [2], c: [4], d: [-2]⟩"
    );
}

#[test]
fn sharing_keeps_strict_unused_failures_and_reverse_failure_order() {
    let source = "f : Vec Int 2 → Vec Int 2
check : Vec Int n → Vec Int n
check(x) ←
  unused ← sum x
  x
f(x) ←
  first ← check(x)
  second ← check(x)
  x → abs";
    let helper = parse_typed(source).unwrap();
    assert!(helper.explain().contains("CPU forward shares call 1"));
    let input = [i64::MIN, -1];
    for inspect in [false, true] {
        let failure = helper.run_with_failure(&input, inspect).unwrap_err();
        assert_eq!(failure.operation.as_deref(), Some("sum"));
        assert_eq!(failure.declaration.unwrap().line, 4);
        assert_eq!(failure.call.unwrap().line, 7);
    }

    let source = "f : Vec F64 1 → Vec F64 1
root : Vec F64 n → Vec F64 n
root(x) ← x → sqrt
f(x) ← grad(sum (root(x) + root(x)),x)";
    let helper = parse_typed(source).unwrap();
    let inline =
        parse_typed("f : Vec F64 1 → Vec F64 1\nf(x) ← grad(sum ((x → sqrt) + (x → sqrt)),x)")
            .unwrap();
    assert!(helper.explain().contains("CPU forward shares call 1"));
    for failure in [
        helper.run_real(&[0.], "").unwrap_err(),
        helper.inspect_real(&[0.], "").unwrap_err(),
        inline.run_real(&[0.], "").unwrap_err(),
    ] {
        assert!(
            failure.contains("(%2): sqrt derivative undefined at zero"),
            "{failure}"
        );
    }
}

#[test]
fn guarded_and_reverse_call_bodies_are_not_reused() {
    let helper = parse_typed(
        "f : Matrix F64 m 2 → Vec F64 6
fixed : Vec F64 6 → Vec F64 6
fixed(x) ← x²
f(x) ←
  flat ← x → flatten
  first ← fixed(flat)
  fixed(flat)",
    )
    .unwrap();
    let plan = helper.explain();
    assert!(plan.contains("check before"), "{plan}");
    assert!(!plan.contains("CPU forward shares"), "{plan}");
    let failure = helper.run_real(&[1., 2.], "").unwrap_err();
    assert!(failure.contains("6 conflicts with 2"), "{failure}");

    let helper = parse_typed(
        "f : Vec F64 n → Vec F64 n
derivative : Vec F64 n → Vec F64 n
derivative(x) ← grad(sum (x²),x)
f(x) ← derivative(x) + derivative(x)",
    )
    .unwrap();
    assert!(!helper.explain().contains("CPU forward shares"));
    assert_eq!(helper.run_real(&[1., 2.], "").unwrap(), "⟨result: [4, 8]⟩");
}

#[test]
fn shared_forward_values_keep_reverse_rounding() {
    let helper = parse_typed(
        "f : Vec F64 1 → Vec F64 1
scale : Vec F64 n → Vec F64 n
scale(x) ← x × 0.1
f(x) ← grad(sum (scale(x) × 5 + scale(x)),x)",
    )
    .unwrap();
    assert!(helper.explain().contains("CPU forward shares call 1"));
    // Merging the reverse slots would multiply 0.1 by the combined adjoint
    // of 6, rounding differently from the two original contributions.
    assert_eq!(helper.real_outputs(&[1.], "").unwrap()[0].values, [0.6]);
}

#[test]
fn imported_array_helpers_and_folded_nominal_entries_share_a_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("projection.tes"),
        format!(
            "{IMPORT}\npub opaque type Receipt ← Receipt(Int)\n\
             pub issue(n) : Int → Receipt ← Receipt(n)"
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("app.tes"),
        "use projection as p\n\
         main(w,x) : Matrix F32 2 2 × Matrix F32 2 2 → Matrix F32 2 2 ← x → p.project(w)\n\
         receipt() : () → p.Receipt ← p.issue(if true then 6 × 7 else quotient(1, 0))",
    )
    .unwrap();
    let command = |args: &[&str], input| {
        let output = cli(root, args, input);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(
        command(&["run", "app.tes"], "1 0 0 1 2 3 4 5").trim(),
        "⟨result: [[2, 3], [4, 5]]⟩"
    );
    assert!(command(&["plan", "app.tes", "--only", "receipt"], "").contains("folded if to 42"));
    assert_eq!(
        command(&["run", "app.tes", "--only", "receipt"], "").trim(),
        "⟨result: <opaque Receipt>⟩"
    );
}

#[test]
fn imported_calls_report_original_argument_declaration_and_parent_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("projection.tes"), IMPORT).unwrap();
    std::fs::write(
        root.join("app.tes"),
        "use projection as p
relay(w,x) : Matrix F32 a 4 × Matrix F32 2 b → Matrix F32 _ _ ← p.project(w,x)
main(w,x) : Matrix F32 3 4 × Matrix F32 2 5 → Matrix F32 _ _ ← relay(w,x)\n",
    )
    .unwrap();
    let project = tessera::modules::Project::load(root.join("app.tes")).unwrap();
    let linked = project.link().unwrap();
    let error = linked.execution_failure(rejected(&linked.source));
    assert!(
        error
            .message
            .contains("k from w axis 0 and x axis 1: 3 conflicts with 5"),
        "{error}"
    );
    assert_eq!(
        error.declaration.unwrap().file.unwrap(),
        root.join("projection.tes")
    );
    let source = std::fs::read_to_string(root.join("app.tes")).unwrap();
    let text = |span: &tessera::SourceSpan| {
        assert_eq!(span.file.as_deref(), Some(root.join("app.tes").as_path()));
        &source.lines().nth(span.line - 1).unwrap()[span.start..span.end]
    };
    assert_eq!(text(&error.call.unwrap()), "p.project(w,x)");
    assert_eq!(
        error.related.iter().map(text).collect::<Vec<_>>(),
        ["w", "x", "relay(w,x)"]
    );
}

#[test]
fn imported_flow_and_residual_guards_work_in_interpreter_and_native_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("projection.tes"), IMPORT).unwrap();
    std::fs::write(root.join("app.tes"),
        "use projection as p
pub main(w,x,y) : Matrix F32 3 2 × Vec F32 q × Vec F32 2 → ⟨a: Matrix F32 2 2 ∥ b: Vec F32 _ ∥ c: Vec F32 _⟩ ←
  packed ← x → reshape [2,_]
  ⟨a: packed → p.project(w) ∥ b: p.identity(x) ∥ c: p.identity(y)⟩\n",
    ).unwrap();
    let good = "1 0 0 1 2 3 1 2 3 4 5 6 8 9";
    let bad = "1 0 0 1 2 3 1 2 3 4 8 9";
    let want = "⟨a: [[7, 11], [16, 23]], b: [1, 2, 3, 4, 5, 6], c: [8, 9]⟩";
    for args in [
        vec!["run", "app.tes"],
        vec!["inspect", "app.tes", "--dims", "q=6"],
    ] {
        let output = cli(root, &args, good);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(want));
    }
    let output = cli(root, &["type", "app.tes"], "");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("check before"));
    let output = cli(root, &["exports", "app.tes", "--expanded"], "");
    let interface = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        interface.contains("Inferred runtime condition") && interface.contains("call 3: n = 2"),
        "{interface}"
    );
    let output = cli(root, &["run", "app.tes", "--dims", "k=3"], good);
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown dimension k"));
    let output = cli(root, &["run", "app.tes"], bad);
    assert!(!output.status.success());
    let details = String::from_utf8_lossy(&output.stderr);
    assert!(details.contains("3 conflicts with 2"), "{details}");
    assert!(
        details.contains("projection.tes:1") && details.contains("app.tes:4"),
        "{details}"
    );
    let output = cli(root, &["run", "app.tes", "--json"], bad);
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["class"], "bounds");
    assert_eq!(failure["operation"], "array_call_shape");
    assert_eq!(failure["declaration"]["line"], 1);
    assert_eq!(failure["call"]["line"], 4);
    assert_eq!(failure["related"].as_array().unwrap().len(), 2);

    let output = cli(
        root,
        &["build", "--backend", "rust", "app.tes", "-o", "kernel"],
        "",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let run_kernel = |args: &[&str]| {
        let mut kernel = Command::new(root.join("kernel"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        kernel
            .stdin
            .take()
            .unwrap()
            .write_all(bad.as_bytes())
            .unwrap();
        kernel.wait_with_output().unwrap()
    };
    let output = run_kernel(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("3 conflicts with 2"));

    let output = run_kernel(&["--json"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let generated: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    for key in [
        "class",
        "operation",
        "counts",
        "declaration",
        "call",
        "related",
    ] {
        assert_eq!(generated[key], failure[key], "{key}");
    }
    assert!(
        generated["message"]
            .as_str()
            .unwrap()
            .contains("3 conflicts with 2")
    );
}
