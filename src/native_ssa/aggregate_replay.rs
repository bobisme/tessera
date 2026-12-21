//! Differential tests from linked Tessera through the interpreter and CPU ABI.
use super::{Constant, eval, llvm};
use crate::modules::Project;
use std::{fmt::Write, fs};

type Case<'a> = (&'a str, &'a [Constant], Option<(&'a str, &'a [Constant])>);

fn replay(source: &str, cases: &[Case<'_>]) {
    replay_object(source, cases, false);
}

fn replay_object(source: &str, cases: &[Case<'_>], cleanup: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let program = linked.composite_program().unwrap();
    let plan = program.scalar_plan().unwrap();
    linked
        .with_native_aggregates(|verified, entry| {
            let module = verified.ssa();
            let function = format!("tessera_fn_{}", entry.0);
            let count = module.functions[entry.0].signature.results.len();
            let lowered = cleanup.then(|| with_scratch(verified, entry));
            let mut body = String::new();
            if cleanup {
                body.push_str(CLEANUP_RUNTIME);
            }
            body.push_str("int main(void) {\n");
            for (input, args, expected) in cases {
                let reference = plan
                    .run_ordered(input, false, None, true, false)
                    .map_err(|failure| linked.execution_failure(failure));
                let args = args
                    .iter()
                    .copied()
                    .map(eval::Value::from)
                    .collect::<Vec<_>>();
                let execution =
                    eval::execute(module, entry, &args, &mut [], eval::Limits::default());
                let sentinel = u64::MAX - 11;
                let mut result = vec![sentinel; count + 1];
                let mut failure = [91, 92, 93, 94];
                let status = match execution.outcome {
                    Ok(values) => {
                        let (text, expected) = expected.expect("expected successful result");
                        assert_eq!(reference, Ok((text.into(), vec![])), "{input}");
                        assert_eq!(
                            values,
                            expected
                                .iter()
                                .copied()
                                .map(eval::Value::from)
                                .collect::<Vec<_>>(),
                            "{input}"
                        );
                        for (word, value) in result.iter_mut().zip(values) {
                            *word = bits(value);
                        }
                        0
                    }
                    Err(eval::EvalError::Failed { site, lane: None }) => {
                        assert!(expected.is_none(), "{input}");
                        assert_eq!(
                            reference,
                            Err(module.static_failure(site).unwrap()),
                            "{input}"
                        );
                        failure[..3].copy_from_slice(&[site.0 as u64, 0, 0]);
                        1
                    }
                    other => panic!("{input}: {other:?}"),
                };
                let mut args = args.into_iter().map(bits).collect::<Vec<_>>();
                if args.is_empty() {
                    args.push(0);
                }
                let initial = words(std::iter::repeat_n(sentinel, count + 1));
                writeln!(
                    body,
                    "{{ uint64_t args[] = {{{}}}, out[] = {{{initial}}}, fail[] = {{91,92,93,94}};",
                    words(args)
                )
                .unwrap();
                writeln!(body, "assert({function}(args,out,fail)=={status});").unwrap();
                for (index, word) in result.iter().enumerate() {
                    writeln!(body, "assert(out[{index}]=={word}ULL);").unwrap();
                }
                for (index, word) in failure.iter().enumerate() {
                    writeln!(body, "assert(fail[{index}]=={word}ULL);").unwrap();
                }
                if cleanup {
                    let audited = lowered.as_ref().unwrap().1;
                    let calls =
                        usize::from(execution.blocks.iter().any(|block| block.0 == audited));
                    writeln!(
                        body,
                        "assert(live == 0 && allocations == {calls} && releases == {calls});"
                    )
                    .unwrap();
                    body.push_str("allocations = releases = 0;\n");
                }
                body.push_str("}\n");
            }
            body.push_str("return 0;\n}\n");
            let c = format!(
                "#include <stdint.h>\n#include <assert.h>\n\
             extern uint32_t {function}(const uint64_t *, uint64_t *, uint64_t *);\n{body}"
            );
            let module = lowered
                .as_ref()
                .map_or(module, |(module, _)| module.verify().unwrap());
            let admitted: Vec<_> = module
                .functions
                .iter()
                .filter(|f| f.body.is_none())
                .map(|f| (f.name.as_str(), &f.signature))
                .collect();
            llvm::tests::with_clang_runtime(dir.path(), module, &admitted, &c);
            #[cfg(feature = "native-cranelift")]
            {
                let object = super::clif::emit(module, &admitted).unwrap();
                super::clif::tests::run_object(&object, &[entry], &body);
            }
        })
        .unwrap();
}

fn words(values: impl IntoIterator<Item = u64>) -> String {
    values
        .into_iter()
        .map(|word| format!("{word}ULL"))
        .collect::<Vec<_>>()
        .join(",")
}

fn bits(value: eval::Value) -> u64 {
    match value {
        eval::Value::Scalar(Constant::I64(n)) => n as u64,
        eval::Value::Scalar(Constant::F32(n)) => n.into(),
        eval::Value::Scalar(Constant::F64(n)) => n,
        eval::Value::Scalar(Constant::Bool(n)) => n.into(),
        eval::Value::Buffer(_) => panic!("fixture requires by-value lanes"),
    }
}

#[test]
fn aggregate_nested_patterns_on_typed_arguments() {
    use Constant::{Bool as B, I64 as I};
    replay(
        "\
main(value) : Result (Option Bool) Int → Int ← match value
  Ok(Some(true)) → 1
  Ok(Some(false)) → 2
  Ok(None) → 3
  Err(code) → code
",
        &[
            (
                r#"[{"ok":{"some":true}}]"#,
                &[I(0), I(1), B(true), I(0)],
                Some(("⟨result: 1⟩", &[I(1)])),
            ),
            (
                r#"[{"ok":{"some":false}}]"#,
                &[I(0), I(1), B(false), I(0)],
                Some(("⟨result: 2⟩", &[I(2)])),
            ),
            (
                r#"[{"ok":null}]"#,
                &[I(0), I(0), B(false), I(0)],
                Some(("⟨result: 3⟩", &[I(3)])),
            ),
            (
                r#"[{"err":42}]"#,
                &[I(1), I(0), B(false), I(42)],
                Some(("⟨result: 42⟩", &[I(42)])),
            ),
        ],
    );
}

#[test]
fn aggregate_records_named_alternatives_and_lazy_arm_failures() {
    use Constant::{Bool as B, I64 as I};
    replay(
        "\
type Choice ← Left(Int) | Right(Bool)
pick(x) : Choice → (Int, Bool) ← match x
  Left(x) if x > 0 → (x, true)
  Left(x) → (0 - x, false)
  Right(x) → (42, x)
main(x) : Int → ⟨chosen: Int ∥ info: (Bool, Option Int)⟩ ←
  pair ← pick(if x = 0 then Right(true) else Left(x))
  base ← ⟨chosen: pair.0 ∥ ok: false⟩
  record ← ⟨base ∥ ok: pair.1⟩
  ⟨chosen: record.chosen ∥ info: (record.ok, if record.ok then Some(7) else None)⟩
",
        &[
            (
                "9",
                &[I(9)],
                Some((
                    "⟨chosen: 9, info: (true, Some(7))⟩",
                    &[I(9), B(true), I(1), I(7)],
                )),
            ),
            (
                "-7",
                &[I(-7)],
                Some((
                    "⟨chosen: 7, info: (false, None)⟩",
                    &[I(7), B(false), I(0), I(0)],
                )),
            ),
            (
                "0",
                &[I(0)],
                Some((
                    "⟨chosen: 42, info: (true, Some(7))⟩",
                    &[I(42), B(true), I(1), I(7)],
                )),
            ),
            ("-9223372036854775808", &[I(i64::MIN)], None),
        ],
    );
}

#[test]
fn aggregate_propagates_and_retags_a_nominal_error_set() {
    use Constant::{Bool as B, I64 as I};
    replay(
        "\
type NumberError ← BadNumber(Int)
type FlagError ← BadFlag(Bool)
read(accept) ← if accept then Ok(8) else Err(BadNumber(9))
f(mode) : Int → Result Int (ErrorSet (FlagError, NumberError)) ←
  if mode = 0 then Err(BadFlag(true)) else Ok(read(mode > 0)?)
",
        &[
            (
                "0",
                &[I(0)],
                Some((
                    "⟨result: Err(BadFlag(true))⟩",
                    &[I(1), I(0), I(0), B(true), I(0)],
                )),
            ),
            (
                "-1",
                &[I(-1)],
                Some((
                    "⟨result: Err(BadNumber(9))⟩",
                    &[I(1), I(0), I(1), B(false), I(9)],
                )),
            ),
            (
                "1",
                &[I(1)],
                Some(("⟨result: Ok(8)⟩", &[I(0), I(8), I(0), B(false), I(0)])),
            ),
        ],
    );
}

#[test]
fn aggregate_result_early_exit_is_scoped_across_native_calls() {
    use Constant::{Bool as B, I64 as I};
    let named = "\
work(r) ←
  value ← r?
  Ok(quotient(10, value))
f(inner, outer, enabled) : Result Int Int × Result Int Int × Bool → Result (Bool, Int) Int ←
  done ← if enabled then work(inner) else Err(0)
  value ← outer?
  worked ← match done
    Ok(_) → true
    Err(_) → false
  Ok((worked, value))
";
    let closure = named
        .replace(
            "work(r) ←\n  value ← r?\n  Ok(quotient(10, value))",
            "make(r) ← () ↦ Ok(quotient(10, r?))",
        )
        .replace(
            "  done ← if enabled then work(inner) else Err(0)",
            "  work ← make(inner)\n  done ← if enabled then work() else Err(0)",
        );
    let cases: [Case<'_>; 5] = [
        (
            r#"[{"err":5},{"ok":7},true]"#,
            &[I(1), I(0), I(5), I(0), I(7), I(0), B(true)],
            Some(("⟨result: Ok((false, 7))⟩", &[I(0), B(false), I(7), I(0)])),
        ),
        (
            r#"[{"ok":2},{"ok":7},true]"#,
            &[I(0), I(2), I(0), I(0), I(7), I(0), B(true)],
            Some(("⟨result: Ok((true, 7))⟩", &[I(0), B(true), I(7), I(0)])),
        ),
        (
            r#"[{"err":5},{"err":6},true]"#,
            &[I(1), I(0), I(5), I(1), I(0), I(6), B(true)],
            Some(("⟨result: Err(6)⟩", &[I(1), B(false), I(0), I(6)])),
        ),
        (
            r#"[{"ok":0},{"err":6},true]"#,
            &[I(0), I(0), I(0), I(1), I(0), I(6), B(true)],
            None,
        ),
        (
            r#"[{"ok":0},{"ok":7},false]"#,
            &[I(0), I(0), I(0), I(0), I(7), I(0), B(false)],
            Some(("⟨result: Ok((false, 7))⟩", &[I(0), B(false), I(7), I(0)])),
        ),
    ];
    for source in [named, closure.as_str()] {
        replay_object(source, &cases, true);
    }
}

// Add one concrete scratch owner to the outlined fixture callee. This probes
// the existing storage pass on its generated return/propagation/trap edges;
// it does not make scratch an aggregate payload.
fn with_scratch(
    verified: super::storage::StorageVerified<'_>,
    entry: super::FunctionId,
) -> (super::Module, super::FunctionId) {
    use super::{
        Effect, FunctionId, Instruction, Metadata, Op, Scalar, Signature, Terminator, Type,
        ValueId,
        storage::{Contract, Owner, Param, ResultMode, cleanup},
    };
    let mut module = (*verified.ssa()).clone();
    let mut contracts = verified.contracts().clone();
    let buffer = Type::Buffer(Scalar::I64);
    let acquire = module
        .declare(
            "take_aggregate_scratch_v1",
            Signature {
                results: vec![buffer],
                effects: [Effect::Host].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    contracts.insert(
        acquire,
        Contract {
            params: vec![],
            results: vec![ResultMode::Allocate {
                owner: Owner::Scratch,
                length: Some(1),
            }],
        },
    );
    let release = module
        .declare(
            "release_aggregate_scratch_v1",
            Signature {
                params: vec![buffer],
                effects: [Effect::Host].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    contracts.insert(
        release,
        Contract {
            params: vec![Param::Release(Owner::Scratch)],
            results: vec![],
        },
    );
    let (index, callee) = module
        .functions
        .iter_mut()
        .enumerate()
        .find(|(index, function)| {
            *index != entry.0
                && function.body.as_ref().is_some_and(|body| {
                    body.blocks.iter().any(|block| {
                        matches!(block.exit.as_ref().unwrap().term, Terminator::Fail { .. })
                    })
                })
        })
        .expect("fixture has an outlined fallible result boundary");
    let body = callee.body.as_mut().unwrap();
    let owner = ValueId(FunctionId(index), body.value_types.len());
    body.value_types.push(buffer);
    body.blocks[0].instructions.insert(
        0,
        Instruction {
            op: Op::Call(acquire, vec![]),
            results: vec![owner],
            metadata: Metadata::default(),
        },
    );
    for function in &mut module.functions {
        function.signature.effects.insert(Effect::Host);
    }
    let checked = module.verify().unwrap();
    assert!(
        checked.verify_storage(&contracts).is_err(),
        "owner must need cleanup"
    );
    let lowered = cleanup::insert(checked, &contracts, &[release], &Default::default()).unwrap();
    (lowered, FunctionId(index))
}

const CLEANUP_RUNTIME: &str = r#"
#include <stdlib.h>
static uint64_t *live;
static unsigned allocations, releases;

uint32_t take_aggregate_scratch_v1(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    (void)args;
    (void)failure;
    assert(live == NULL);
    live = malloc(sizeof(*live));
    assert(live != NULL);
    *live = 42;
    out[0] = (uintptr_t)live;
    out[1] = 1;
    ++allocations;
    return 0;
}

uint32_t release_aggregate_scratch_v1(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    (void)out;
    (void)failure;
    assert(live != NULL && args[0] == (uintptr_t)live && args[1] == 1 && *live == 42);
    free(live);
    live = NULL;
    ++releases;
    return 0;
}
"#;

#[test]
fn aggregate_refuses_non_value_payload_before_the_consumer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, "f(x) : Option Bytes → Option Bytes ← x\n").unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let error = linked
        .with_native_aggregates(|_, _| panic!("layout reached consumer"))
        .unwrap_err();
    assert_eq!(
        error.class,
        crate::FailureClass::UnsupportedTarget,
        "{error}"
    );
}
