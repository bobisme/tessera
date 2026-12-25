use tessera::{
    ExecutionFailure, FailureClass,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project, ProviderError},
};

const FIXTURE: &str = "tests/fixtures/streams.tes";

#[derive(Default)]
struct Reader {
    reads: Vec<String>,
    stop_at: Option<usize>,
}

impl EffectProvider for Reader {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::ReadText
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        if self.stop_at == Some(self.reads.len()) {
            Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                "test",
                "cancelled",
            ))
        } else {
            Ok(())
        }
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.reads.push(path.into());
        match path {
            "a" => Ok("first".into()),
            "b" => Ok("second".into()),
            _ => Err(tessera::modules::IoError::NotFound.into()),
        }
    }
}

fn grants() -> EffectGrants {
    ["a", "b", "missing"]
        .into_iter()
        .fold(EffectGrants::default(), EffectGrants::read)
}

#[test]
fn stream_pulls_exactly_the_requested_prefix_and_stops_at_the_first_error() {
    let project = Project::load(FIXTURE).unwrap();
    let linked = project.link_entry(Some("readFirst"), false).unwrap();
    let plan = linked.scalar_plan().unwrap();
    assert!(plan.explain().contains("one invocation per pull"));
    let rights = grants();
    for (bound, paths, expected, reads) in [
        (0, r#"["a","b","missing"]"#, "Ok([])", &[][..]),
        (
            2,
            r#"["a","b","missing"]"#,
            r#"Ok(["first", "second"])"#,
            &["a", "b"][..],
        ),
        (
            3,
            r#"["a","b","missing","a"]"#,
            "Err(NotFound)",
            &["a", "b", "missing"][..],
        ),
        (
            8,
            r#"["a","b"]"#,
            r#"Ok(["first", "second"])"#,
            &["a", "b"][..],
        ),
    ] {
        for reference in [false, true] {
            let mut reader = Reader::default();
            let mut binding = EffectBindings::new(&mut reader, &rights, &rights, &rights);
            let input = format!("[{bound},{paths}]");
            let (result, _) = if reference {
                plan.reference(&input, false, &mut binding)
            } else {
                plan.run(&input, false, &mut binding)
            }
            .unwrap();
            assert!(result.contains(expected), "{result}");
            assert_eq!(reader.reads, reads);
        }
    }

    let mut reader = Reader {
        stop_at: Some(1),
        ..Reader::default()
    };
    let failure = plan
        .run(
            r#"[3,["a","b","missing"]]"#,
            false,
            &mut EffectBindings::new(&mut reader, &rights, &rights, &rights),
        )
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::HostAbort);
    assert_eq!(reader.reads, ["a"]);
}

#[test]
fn cancel_is_pure_and_never_pulls() {
    let project = Project::load(FIXTURE).unwrap();
    let linked = project.link_entry(Some("abandon"), false).unwrap();
    let plan = linked.scalar_plan().unwrap();
    let rights = grants();
    let mut reader = Reader::default();
    plan.run(
        r#"[["a","b","missing"]]"#,
        false,
        &mut EffectBindings::new(&mut reader, &rights, &rights, &rights),
    )
    .unwrap();
    assert!(reader.reads.is_empty());
}

#[test]
fn mapping_keeps_capture_evaluation_strict_and_mapped_reads_lazy() {
    let project = Project::load(FIXTURE).unwrap();
    let linked = project.link_entry(Some("mapFirst"), false).unwrap();
    let plan = linked.scalar_plan().unwrap();
    let rights = grants();
    for (bound, expected, reads) in [(0, "Ok([])", &["a"][..]), (1, "Ok([11])", &["a", "b"][..])] {
        let mut reader = Reader::default();
        let (result, _) = plan
            .run(
                &format!(r#"[{bound},["b","missing"]]"#),
                false,
                &mut EffectBindings::new(&mut reader, &rights, &rights, &rights),
            )
            .unwrap();
        assert!(result.contains(expected), "{result}");
        assert_eq!(reader.reads, reads);
    }
}

#[test]
fn producer_effects_are_latent_until_a_consumer_pulls() {
    use tessera::modules::Target;
    let project = Project::load(FIXTURE).unwrap();
    let module = std::fs::canonicalize(FIXTURE).unwrap();
    let summary = |name: &str| {
        project
            .effects(&Target {
                module: module.clone(),
                definition: Some(name.into()),
            })
            .unwrap()
    };
    assert!(summary("producer").inferred.is_empty());
    assert!(
        summary("producer")
            .latent_stream_effects
            .contains("fs.read")
    );
    assert!(summary("readFirst").inferred.contains("fs.read"));
    assert!(summary("abandon").inferred.is_empty());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bound.tes");
    std::fs::write(
        &file,
        "use std.fs (tryReadText)\n\
         pull(stream) ← takeUpTo(1, stream)\n\
         main(path)\n  : String\n  → Result (Seq String) IOError\n  effects\n  \
         ← pull(streamFrom([path]) → mapStream(tryReadText))\n",
    )
    .unwrap();
    let error = Project::load(&file).unwrap_err();
    assert!(error.contains("does not include 'fs.read'"), "{error}");
}

#[test]
fn a_stream_returned_by_a_supplied_factory_preserves_latent_effects_across_modules() {
    use tessera::modules::{OrderedPlan, Target};

    let fixture = "tests/fixtures/effect-parameters/streams.tes";
    let project = Project::load(fixture).unwrap();
    let module = std::fs::canonicalize(fixture).unwrap();
    let effects = |name: &str| {
        project
            .effects(&Target {
                module: module.clone(),
                definition: Some(name.into()),
            })
            .unwrap()
    };
    assert!(effects("producer").inferred.is_empty());
    assert_eq!(
        effects("producer").latent_stream_effects,
        ["fs.read"].into()
    );
    assert_eq!(effects("main").inferred, ["fs.read"].into());
    assert!(effects("abandon").inferred.is_empty());
    assert!(effects("quotients").checked_failures.is_empty());
    assert!(
        effects("quotients")
            .latent_stream_checked_failures
            .contains("arithmetic")
    );

    let linked = project.link_entry(Some("main"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let abandon = project.link_entry(Some("abandon"), false).unwrap();
    let cancel = abandon.scalar_plan().unwrap();
    let grants = grants();
    for run in [OrderedPlan::run, OrderedPlan::reference] {
        let mut reader = Reader::default();
        let mut bindings = EffectBindings::new(&mut reader, &grants, &grants, &grants);
        run(&cancel, r#"[["b","a","missing"]]"#, false, &mut bindings).unwrap();
        assert!(reader.reads.is_empty());
        let mut bindings = EffectBindings::new(&mut reader, &grants, &grants, &grants);
        assert_eq!(
            run(&plan, r#"[["b","a","missing"]]"#, false, &mut bindings)
                .unwrap()
                .0,
            "⟨result: Ok([\"second\", \"first\"])⟩"
        );
        assert_eq!(reader.reads, ["b", "a"]);
    }

    let error = Project::load("tests/fixtures/effect-parameters/stream-bound.tes").unwrap_err();
    for part in ["effects bound", "fs.read", "takeUpTo at", "tryReadText at"] {
        assert!(error.contains(part), "missing {part}: {error}");
    }
}

#[test]
fn stream_moves_captures_and_checked_bounds() {
    use tessera::composite::Program;
    let plan = Program::parse(
        "main : Int → Result (Seq Int) String\n\
         add(k, x) ← Ok(k + x)\n\
         main(n) ← streamFrom([1,2,3]) → mapStream(add(10)) → takeUpTo(n)",
    )
    .unwrap();
    assert!(
        plan.run_scalars("2", false)
            .unwrap()
            .0
            .contains("Ok([11, 12])")
    );
    assert_eq!(
        plan.run_scalars("-1", false).unwrap_err().class,
        FailureClass::Precondition
    );
    let reuse = Program::parse(
        "main : () → Result (Seq Int) String\n\
         main() ←\n  s ← streamFrom([1,2])\n  t ← s → mapStream(x ↦ Ok(x))\n  \
                              _ ← t → takeUpTo(0) → discard\n  s → takeUpTo(1)",
    )
    .err()
    .expect("accepted a second move of a stream");
    assert!(reuse.contains("already moved"), "{reuse}");
    for (text, message) in [
        (
            "main : () → Stream Int Never\nmain() ← streamFrom([1])",
            "cannot escape",
        ),
        (
            "main : () → String\nmain() ← serializeSorted(streamFrom([1]))",
            "ordinary data",
        ),
    ] {
        assert!(Program::parse(text).err().unwrap().contains(message));
    }
}

#[test]
fn parallel_callbacks_cannot_capture_or_pull_even_pure_streams() {
    use tessera::composite::Program;
    for (body, message) in [
        (
            "s ← streamFrom([1,2])\n  xs → parMap(x ↦ if x = 0 then true else isOk(takeUpTo(x, s)))",
            "parMap callback cannot capture a Stream",
        ),
        (
            "s ← streamFrom([1,2])\n  xs → parMap(consume(s))",
            "parMap callback cannot capture a Stream",
        ),
        (
            "xs → parMap(x ↦ isOk(takeUpTo(x, streamFrom([1,2]))))",
            "parMap callback cannot operate on a Stream",
        ),
    ] {
        let source = format!(
            "main : Seq Int → Seq Bool\nconsume(s, n) ← isOk(takeUpTo(n, s))\nmain(xs) ←\n  {body}"
        );
        let error = Program::parse(&source)
            .err()
            .expect("parMap admitted a stream");
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn live_stream_stays_in_parent_while_strict_values_are_mapped() {
    use tessera::composite::Program;
    let plan = Program::parse(
        "main : Seq Int → Result (Seq Int) Never\n\
         main(xs) ←\n  s ← unfoldStream(i ↦ Ok(Some((quotient(10, 3 - i), i + 1))), 1)\n  \
         mapped ← xs → parMap(x ↦ x + 1)\n  \
         s → takeUpTo(length(mapped))",
    )
    .unwrap();
    let (result, _) = plan.run_scalars("[[1,2]]", false).unwrap();
    assert!(result.contains("Ok([5, 10])"), "{result}");
}

#[test]
fn repeated_constructor_calls_with_the_same_operand_are_independent() {
    use tessera::composite::Program;
    let plan = Program::parse(
        "main : Seq Int → Result (Seq Int) Never\n\
         producer(xs) ← streamFrom(xs)\n\
         main(xs) ←\n  _ ← producer(xs) → cancelStream\n  producer(xs) → takeUpTo(2)",
    )
    .unwrap();
    assert_eq!(
        plan.run_scalars("[[1,2,3]]", false).unwrap().0,
        "⟨result: Ok([1, 2])⟩"
    );
}

/// The native runtime keeps no record of the streams it has read, so nothing
/// but the checker stops a second read. One case for each way to try it.
#[test]
fn a_stream_is_consumed_at_most_once() {
    const MOVED: &str = "already moved";
    const REPEATED: &str =
        "cannot move an affine capture in a repeated callback, guard or contract";
    const DATA: &str = "cannot use a Stream as ordinary data";
    const LAST: &str = "  length(takeUpTo(1, s)?) → Ok\n";
    let check = |helpers: &str, body: &str| {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("main.tes");
        let source = format!(
            "use std.fs (streamFile, withFile, readUpTo)\nuse std.seq (any)\nuse std.text (countUtf8Words)\n\
             {helpers}main(p) : String → Result Int IOError ←\n  s ← streamFile(2, p)\n{body}"
        );
        std::fs::write(&file, &source).unwrap();
        let planned = || -> Result<(), String> {
            let project = Project::load(&file)?;
            project.link_entry(None, false)?.scalar_plan()?;
            Ok(())
        };
        planned().map_err(|error| format!("{source}{error}\n"))
    };
    let mut wrong = Vec::new();
    for (helpers, body) in [
        ("", LAST),
        ("", "  Ok(length(p))\n"),
        ("", "  c ← cancelStream(s)\n  Ok(1)\n"),
        ("", "  c ← countUtf8Words((9, 9, 9), s)?\n  Ok(1)\n"),
        ("", "  (t, n) ← (s, 1)\n  length(takeUpTo(n, t)?) → Ok\n"),
        // Only one of two branches runs.
        (
            "",
            "  a ← (if length(p) > 3 then takeUpTo(1, s) else takeUpTo(2, s))?\n  Ok(1)\n",
        ),
        (
            "",
            "  t ← if length(p) > 3 then s else streamFile(1, p)\n  length(takeUpTo(1, t)?) → Ok\n",
        ),
        (
            "",
            "  a ← match Some(length(p))\n    Some(n) → takeUpTo(n, s)\n    None → takeUpTo(1, s)\n  Ok(1)\n",
        ),
        ("f(t) ← takeUpTo(1, t)\n", "  length(f(s)?) → Ok\n"),
        (
            "",
            "  a ← withFile(p, ReadOnly, f ↦ takeUpTo(1, s))?\n  Ok(1)\n",
        ),
        // Each turn makes a stream of its own.
        (
            "g(p, n) ← if isOk(takeUpTo(1, streamFile(2, p))) then n + 1 else n\n",
            "  Ok(iterate(g(p), 3, 0))\n",
        ),
    ] {
        if let Err(error) = check(helpers, body) {
            wrong.push(error);
        }
    }
    // The first use in `body`, and then a second one.
    for (helpers, body) in [
        ("", "  a ← takeUpTo(1, s)\n"),
        ("", "  a ← takeUpTo(0, s)\n"),
        ("", "  a ← cancelStream(s)\n"),
        ("", "  a ← countUtf8Words((9, 9, 9), s)\n"),
        ("", "  t ← s\n  a ← takeUpTo(1, t)\n"),
        ("", "  t : Stream Bytes IOError ← s\n  a ← takeUpTo(1, t)\n"),
        ("", "  t ← mapStream(x ↦ Ok(x), s)\n"),
        ("", "  (t, n) ← (s, 1)\n  a ← takeUpTo(n, t)\n"),
        ("f(t) ← takeUpTo(1, t)\n", "  a ← f(s)\n"),
        ("f(t) ← t\n", "  a ← takeUpTo(1, f(s))\n"),
        (
            "",
            "  a ← if length(p) > 3 then takeUpTo(1, s) else Ok([])\n",
        ),
        (
            "",
            "  t ← if length(p) > 3 then s else streamFile(1, p)\n  a ← takeUpTo(1, t)\n",
        ),
        (
            "",
            "  a ← match Some(length(p))\n    Some(n) → takeUpTo(n, s)\n    None → Ok([])\n",
        ),
        ("", "  a ← length(p) > 3 ∧ isOk(takeUpTo(1, s))\n"),
        (
            "",
            "  a ← 0 < length(p) < (if isOk(takeUpTo(1, s)) then 9 else 8)\n",
        ),
        (
            "",
            "  a ← mapErr(e ↦ isOk(takeUpTo(1, s)), takeUpTo(1, streamFile(1, p)))\n",
        ),
        ("", "  a ← withFile(p, ReadOnly, f ↦ takeUpTo(1, s))\n"),
    ] {
        match check(helpers, &format!("{body}{LAST}")) {
            Err(error) if error.contains(MOVED) => {}
            other => wrong.push(format!("{body}{other:?}")),
        }
    }
    for (helpers, body, message) in [
        // Two uses that are not one after the other in `main`.
        (
            "",
            "  (t, u) ← (s, s)\n  a ← takeUpTo(1, t)?\n  length(takeUpTo(1, u)?) → Ok\n",
            MOVED,
        ),
        (
            "f(t, u) ← isOk(takeUpTo(1, t)) ∧ isOk(takeUpTo(1, u))\n",
            "  a ← f(s, s)\n  Ok(1)\n",
            MOVED,
        ),
        // Within one turn of a loop.
        (
            "g(p, n) ←\n  t ← streamFile(2, p)\n  a ← isOk(takeUpTo(1, t))\n  if isOk(takeUpTo(1, t)) then n + 1 else n\n",
            "  Ok(iterate(g(p), 3, 0))\n",
            MOVED,
        ),
        // Code that runs more than once cannot use a stream from outside.
        (
            "",
            "  a ← map(n ↦ isOk(takeUpTo(n, s)), [1,2])\n  Ok(1)\n",
            REPEATED,
        ),
        (
            "",
            "  a ← filter(n ↦ isOk(takeUpTo(n, s)), [1,2])\n  Ok(1)\n",
            REPEATED,
        ),
        (
            "",
            "  a ← any(n ↦ isOk(takeUpTo(n, s)), [1,2])\n  Ok(1)\n",
            REPEATED,
        ),
        (
            "",
            "  a ← fold((t, n) ↦ if isOk(takeUpTo(n, s)) then t + 1 else t, 0, [1,2])\n  Ok(1)\n",
            REPEATED,
        ),
        (
            "",
            "  a ← iterate(n ↦ if isOk(takeUpTo(n, s)) then n + 1 else n, 3, 0)\n  Ok(1)\n",
            REPEATED,
        ),
        (
            "",
            "  a ← match Some(length(p))\n    Some(n) if isOk(takeUpTo(n, s)) → 1\n    _ → 2\n  Ok(a)\n",
            REPEATED,
        ),
        // A stream cannot be kept in anything that copies it.
        ("", "  t ← iterate(u ↦ u, 3, s)\n  Ok(1)\n", DATA),
        ("", "  t ← scan((u, n) ↦ u, s, [1,2])\n  Ok(1)\n", DATA),
        ("", "  t ← Some(s)\n  Ok(1)\n", DATA),
        ("", "  t ← [s]\n  Ok(1)\n", DATA),
        (
            "",
            "  t ← if length(p) > 3 then (s, 1) else (s, 2)\n  Ok(1)\n",
            DATA,
        ),
        (
            "type Box ← Box(Stream Bytes IOError)\n",
            "  t ← Box(s)\n  Ok(1)\n",
            DATA,
        ),
        (
            "",
            "  a ← withFile(p, ReadOnly, f ↦ Ok(s))?\n  Ok(1)\n",
            DATA,
        ),
    ] {
        match check(helpers, body) {
            Err(error) if error.contains(message) => {}
            other => wrong.push(format!("{body}{other:?}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "{}",
        wrong.join(
            "
"
        )
    );
}
