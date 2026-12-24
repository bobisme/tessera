//! The opt-in boundary from existing typed plans to verified native SSA.
use super::Program;
use super::arrays::native_ssa::{
    NativeArray,
    retained::{RankedAdapter, RankedFailures},
};
use crate::modules::Linked;
use crate::native_ssa::launcher::explain::FusionBarrier;
use crate::native_ssa::{
    self, FunctionId, Module, Verified,
    storage::{Contracts, StorageVerified},
};
use crate::{ExecutionFailure, FailureClass};

mod tasks;

pub(crate) const TARGET: &str = "native-ssa";

impl Program {
    /// Prepare an ordered sequence of verified private-ABI whole-buffer
    /// kernels. Bind shapes separately for each invocation.
    #[allow(dead_code)]
    pub(crate) fn native_array<'a>(
        &'a self,
        linked: Option<&'a Linked>,
    ) -> Result<NativeArray<'a>, ExecutionFailure> {
        if let Some(plan) = &self.arrays {
            NativeArray::ranked(plan, linked)
        } else if self.scalars.is_none() {
            NativeArray::vector(&self.graph, self.input, linked)
        } else {
            Err(unsupported(
                "entry",
                "expected a typed array or vector plan",
            ))
        }
    }

    /// Consume a verified kernel over already-admitted, unrefined scalar
    /// inputs. Input admission, execution limits and runtime dispatch belong
    /// to the caller; this boundary does not perform them or fall back.
    #[allow(dead_code)] // The machine backend selector is not wired up yet.
    pub(crate) fn with_native_ssa<T>(
        &self,
        linked: Option<&Linked>,
        consume: impl FnOnce(Verified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        let plan = self.scalars.as_ref().ok_or_else(|| {
            let kind = if self.arrays.is_some() {
                "array"
            } else {
                "vector"
            };
            unsupported(
                "entry",
                format!("{kind} plans are not supported by native SSA"),
            )
        })?;
        let (module, entry) = plan.lower_native_ssa(linked)?;
        Ok(consume(module.verify().map_err(invalid_ssa)?, entry))
    }
}

impl Linked {
    #[allow(dead_code)] // The machine backend selector is not wired up yet.
    pub(crate) fn with_native_ssa<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.native_ssa_program()?
            .with_native_ssa(Some(self), consume)
    }

    /// Consume a verified mixed scalar/ranked module. The caller admits
    /// canonical dense ABI inputs and decodes returned site and lane words.
    #[allow(dead_code)]
    pub(crate) fn with_native_ranked_calls<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId, &RankedFailures) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        let plan = program.scalars.as_ref().ok_or_else(|| {
            unsupported(
                "entry",
                "retained ranked calls require a typed scalar caller",
            )
        })?;
        let mut adapter = RankedAdapter::new(self);
        let (module, entry, contracts) = plan.lower_native_ssa_with_arrays(
            Some(self),
            Some(&mut |call, module, contracts| adapter.lower(call, module, contracts)),
        )?;
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(|error| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "native SSA storage",
                    error.to_string(),
                )
            })?;
        Ok(consume(verified, entry, adapter.failures()))
    }

    /// Private aggregate entry: the caller supplies already-admitted tags
    /// and scalar words in the typed layout order.
    #[allow(dead_code)]
    pub(crate) fn with_native_aggregates<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_aggregate_inputs(None, consume)
    }

    /// Private Seq Int entry over admitted, initialized i64 spans. Result
    /// spans transfer independent ownership and use nc_seq_i64_release_v1.
    #[allow(dead_code)]
    pub(crate) fn with_native_sequence<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_native_flat_collections(false, consume)
    }

    /// Private ordered Int map/set adapter. In the word ABI, a map uses
    /// interleaved key/value words and a set uses key words in insertion order.
    #[allow(dead_code)]
    pub(crate) fn with_native_tables<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_native_flat_collections(true, consume)
    }

    /// The general value profile over the same private ABI.
    #[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    pub(crate) fn with_native_values<T>(
        &self,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_lowered(|plan| plan.lower_native_values(self), consume)
    }

    fn with_native_flat_collections<T>(
        &self,
        tables: bool,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_lowered(
            |plan| {
                if tables {
                    plan.lower_native_tables(self)
                } else {
                    plan.lower_native_sequence(self)
                }
            },
            consume,
        )
    }

    fn with_lowered<T>(
        &self,
        lower: impl FnOnce(
            &super::scalars::Plan,
        ) -> Result<(Module, FunctionId, Contracts), ExecutionFailure>,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        let plan = program.scalars.as_ref().ok_or_else(|| {
            unsupported("entry", "collection lowering requires a typed scalar plan")
        })?;
        let (mut module, entry, contracts) = lower(plan)?;
        // The callers of this ABI keep a failure record of four words.
        module.wide_failures = false;
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(|error| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "native SSA storage",
                    error.to_string(),
                )
            })?;
        Ok(consume(verified, entry))
    }

    #[allow(dead_code)]
    pub(crate) fn native_sequence_failure(
        &self,
        module: Verified<'_>,
        site: native_ssa::SiteId,
        lanes: &[u64],
    ) -> Option<ExecutionFailure> {
        super::scalars::native_ssa::sequence_failure(module, site, lanes)
            .map(|failure| self.execution_failure(failure))
    }

    /// Transfer the active text owners of a typed aggregate input. Case pairs
    /// identify the flattened SSA tag lane and the admitted discriminant.
    #[allow(dead_code)]
    pub(crate) fn with_native_owned_aggregates<T>(
        &self,
        cases: &[(usize, usize)],
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        self.with_aggregate_inputs(Some(cases), consume)
    }

    fn with_aggregate_inputs<T>(
        &self,
        owned_cases: Option<&[(usize, usize)]>,
        consume: impl FnOnce(StorageVerified<'_>, FunctionId) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        let plan = program.scalars.as_ref().ok_or_else(|| {
            unsupported("entry", "aggregate lowering requires a typed scalar plan")
        })?;
        let (module, entry, contracts) = plan.lower_native_aggregates(self, owned_cases)?;
        let verified = module
            .verify()
            .map_err(invalid_ssa)?
            .verify_storage(&contracts)
            .map_err(|error| {
                ExecutionFailure::new(
                    FailureClass::Diagnostic,
                    "native SSA storage",
                    error.to_string(),
                )
            })?;
        Ok(consume(verified, entry))
    }

    /// Consume the verified body together with its standalone launcher metadata.
    /// The backend selects and links a precompiled launcher separately.
    #[allow(dead_code)] // The machine backend selector is not wired up yet.
    pub(crate) fn with_native_ssa_launcher<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, FunctionId, native_ssa::launcher::Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        self.with_scalar_launcher(&program, consume)
    }

    /// Try the narrow profiles first. An entry that they refuse is lowered
    /// once more with general variants, Result, Option and owned payloads.
    fn with_scalar_launcher<T>(
        &self,
        program: &Program,
        consume: impl FnOnce(Verified<'_>, FunctionId, native_ssa::launcher::Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let mut consume = Some(consume);
        let mut once = |module: Verified<'_>, entry, launcher| {
            let consume = consume.take().expect("one launcher per entry");
            consume(module, entry, launcher)
        };
        let failure = match self.with_narrow_launcher(program, &mut once) {
            Err(failure) if failure.class == FailureClass::UnsupportedTarget => failure,
            result => return result,
        };
        match &program.scalars {
            Some(plan) if plan.lints().is_empty() => plan.with_flat_launcher(self, true, &mut once),
            _ => Err(failure),
        }
    }

    fn with_narrow_launcher<T>(
        &self,
        program: &Program,
        consume: impl FnOnce(Verified<'_>, FunctionId, native_ssa::launcher::Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        if let Some(plan) = &program.scalars
            && plan.has_native_flat_collections(self)
        {
            return plan.with_flat_launcher(self, false, consume);
        }
        if let Some(plan) = &program.scalars
            && plan.has_native_text_signature()
        {
            let (module, entry, contracts) = plan.lower_native_text(Some(self))?;
            let verified = module
                .verify()
                .map_err(invalid_ssa)?
                .verify_storage(&contracts)
                .map_err(|error| {
                    ExecutionFailure::new(
                        FailureClass::Diagnostic,
                        "native SSA storage",
                        error.to_string(),
                    )
                })?;
            let (admission, slots) = plan.launcher_admission(self)?;
            let memory_refusal = plan
                .check_execution_limits(crate::ExecutionLimits {
                    memory: Some(0),
                    ..Default::default()
                })
                .err()
                .map(|error| self.execution_failure(error));
            let launcher = native_ssa::launcher::Launcher::text(
                verified,
                entry,
                self,
                admission,
                slots,
                memory_refusal,
            )?;
            return Ok(consume(verified.ssa(), entry, launcher));
        }
        program.with_native_ssa(Some(self), |module, entry| {
            let plan = program.scalars.as_ref().expect("verified scalar entry");
            let (admission, slots) = plan.launcher_admission(self)?;
            let launcher =
                native_ssa::launcher::Launcher::new(module, entry, self, admission, slots)?;
            Ok(consume(module, entry, launcher))
        })?
    }

    /// Prepare an ordered ranked-array or vector launcher with the same
    /// verified whole-buffer SSA module the selected emitter will consume.
    #[allow(dead_code)] // Used by the machine backend selector.
    pub(crate) fn with_native_array_launcher<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, native_ssa::launcher::Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        self.with_array_launcher(&program, false, false, |module, launcher, _| {
            consume(module, launcher)
        })
    }

    fn with_array_launcher<T>(
        &self,
        program: &Program,
        fuse: bool,
        explain: bool,
        consume: impl FnOnce(Verified<'_>, native_ssa::launcher::Launcher, &[FusionBarrier]) -> T,
    ) -> Result<T, ExecutionFailure> {
        let mut array = program.native_array(Some(self))?;
        let mut barriers = Vec::new();
        let fusions = match (fuse, explain) {
            (false, _) => Vec::new(),
            (true, false) => array.compile_fusions(|_| {})?,
            (true, true) => array.compile_fusions(|barrier| barriers.push(barrier))?,
        };
        let launcher = array.launcher(self, &fusions)?;
        array.ensure_emitter_entry()?;
        Ok(consume(array.verified()?, launcher, &barriers))
    }

    pub(crate) fn with_native_launcher<T>(
        &self,
        fuse: bool,
        explain: bool,
        consume: impl FnOnce(Verified<'_>, native_ssa::launcher::Launcher, &[FusionBarrier]) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        if program.scalars.is_some() {
            self.with_scalar_launcher(&program, |module, _, launcher| {
                consume(module, launcher, &[])
            })
        } else {
            self.with_array_launcher(&program, fuse, explain, consume)
        }
    }

    pub(crate) fn with_snapshot_launcher<T>(
        &self,
        consume: impl FnOnce(Verified<'_>, native_ssa::launcher::Launcher) -> T,
    ) -> Result<T, ExecutionFailure> {
        let program = self.native_ssa_program()?;
        let plan = program.scalars.as_ref().ok_or_else(|| {
            unsupported(
                "snapshots",
                "native snapshots require a typed primitive scalar entry",
            )
        })?;
        let (module, entry) = plan.lower_native_snapshots(self)?;
        let verified = module.verify().map_err(invalid_ssa)?;
        let (admission, slots) = plan.launcher_admission(self)?;
        let launcher =
            native_ssa::launcher::Launcher::snapshots(verified, entry, self, admission, slots)?;
        Ok(consume(verified, launcher))
    }

    fn native_ssa_program(&self) -> Result<Program, ExecutionFailure> {
        let row_only = self.only_row_origins();
        if self.has_host_calls() && !row_only {
            let message = "ordered host effects are not supported by native SSA";
            return Err(self
                .scalar_plan()
                .ok()
                .and_then(|plan| plan.effect_free_refusal(message))
                .unwrap_or_else(|| unsupported("entry", message)));
        }
        let mut program = self
            .program_with_origins()
            .map_err(|failure| self.execution_failure(failure))?;
        if row_only && let Some(plan) = &mut program.scalars {
            plan.erase_origins();
        }
        Ok(program)
    }
}

pub(super) fn unsupported(operation: &str, message: impl Into<String>) -> ExecutionFailure {
    ExecutionFailure::unsupported_target(operation, TARGET, message)
}

pub(super) fn invalid_ssa(error: native_ssa::Error) -> ExecutionFailure {
    if let native_ssa::Problem::Unsupported(why) = error.kind {
        return unsupported("native SSA", why);
    }
    ExecutionFailure::new(FailureClass::Diagnostic, "native SSA", error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        modules::Project,
        native_ssa::{Constant, eval},
    };
    use std::fs;

    #[test]
    fn linked_entry_lowers_renamed_helpers_from_typed_plan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let entry = root.join("entry.tes");
        let helper = root.join("helper.tes");
        for (function, imported, literal) in [("choose", "pick", 17), ("changed", "other", 29)] {
            fs::write(
                &helper,
                format!("pub {imported}(x) : Int → Int ← {literal}\n"),
            )
            .unwrap();
            fs::write(&entry, format!(
                "use helper ({imported} as local)\n{function}(input) : Int → Int ← local(input)\n"
            )).unwrap();
            let linked = Project::load(&entry).unwrap().link().unwrap();
            linked
                .with_native_ssa(|module, id| {
                    let dump = module.dump(Some(&root));
                    assert!(dump.contains("\"helper.tes\":1:"), "{dump}");
                    assert!(dump.contains("inlined-at=\"entry.tes\":2:"), "{dump}");
                    let result = eval::execute(
                        module,
                        id,
                        &[Constant::I64(0).into()],
                        &mut [],
                        eval::Limits::default(),
                    );
                    assert_eq!(result.outcome, Ok(vec![Constant::I64(literal).into()]));
                })
                .unwrap();
        }
    }

    #[test]
    fn unsupported_plans_do_not_reach_consumers() {
        for (source, expected) in [
            (
                "f(xs) ← xs → sum\n",
                "vector plans are not supported by native SSA",
            ),
            (
                "multiply : Matrix Int m k × Matrix Int k n → Matrix Int m n\nmultiply(a, b) ← a @ b\n",
                "array plans are not supported by native SSA",
            ),
            (
                "f : Seq Int → Int\nf(x) ← length x\n",
                "native SSA does not support input type Seq Int",
            ),
        ] {
            let program = Program::parse(source).unwrap();
            let error = program
                .with_native_ssa(None, |_, _| panic!("must refuse before consuming SSA"))
                .unwrap_err();
            assert_eq!(error.class, FailureClass::UnsupportedTarget);
            assert_eq!(error.target.as_deref(), Some(TARGET));
            assert_eq!(error.message, expected);
        }
    }

    fn raw_value(value: Constant) -> String {
        match value {
            Constant::I64(value) => value.to_string(),
            Constant::F32(value) => f32::from_bits(value).to_string(),
            Constant::F64(value) => f64::from_bits(value).to_string(),
            Constant::Bool(value) => value.to_string(),
        }
    }

    fn differential(
        program: &Program,
        linked: Option<&Linked>,
        args: &[Constant],
    ) -> Result<Constant, ExecutionFailure> {
        let raw = args
            .iter()
            .copied()
            .map(raw_value)
            .collect::<Vec<_>>()
            .join(" ");
        let reference = program
            .scalars
            .as_ref()
            .unwrap()
            .run_ordered(&raw, false, None, true, false)
            .map_err(|error| match linked {
                Some(linked) => linked.execution_failure(error),
                None => error,
            });
        let result = program
            .with_native_ssa(linked, |module, id| {
                let args = args
                    .iter()
                    .copied()
                    .map(eval::Value::from)
                    .collect::<Vec<_>>();
                match eval::execute(module, id, &args, &mut [], eval::Limits::default()).outcome {
                    Ok(results) => {
                        let [eval::Value::Scalar(value)] = results.as_slice() else {
                            panic!("expected one scalar result, got {results:?}");
                        };
                        Ok(*value)
                    }
                    Err(eval::EvalError::Failed { site, lane: None }) => Err(module
                        .static_failure(site)
                        .expect("scalar guard has a static diagnostic")),
                    Err(error) => panic!("unexpected evaluator error: {error:?}"),
                }
            })
            .unwrap();
        let formatted = result
            .clone()
            .map(|value| (format!("⟨result: {}⟩", raw_value(value)), Vec::new()));
        assert_eq!(formatted, reference, "inputs {raw}");
        result
    }

    #[test]
    fn integer_failures_keep_source_order_and_distinguish_zero_from_overflow() {
        use Constant::I64 as I;
        let program =
            Program::parse("f : Int × Int → Int\nf(x, y) ←\n  sum ← x + 1\n  quotient(sum, y)\n")
                .unwrap();
        for (args, operation, message) in [
            ([I(i64::MAX), I(0)], "add", "integer overflow"),
            ([I(i64::MIN), I(0)], "quotient", "division by zero"),
        ] {
            let failure = differential(&program, None, &args).unwrap_err();
            assert_eq!(failure.operation.as_deref(), Some(operation));
            assert_eq!(failure.message, message);
        }
        assert_eq!(
            differential(&program, None, &[I(i64::MAX - 1), I(1)]),
            Ok(I(i64::MAX))
        );
        let quotient = Program::parse("f : Int × Int → Int\nf(x, y) ← quotient(x, y)\n").unwrap();
        let overflow = differential(&quotient, None, &[I(i64::MIN), I(-1)]).unwrap_err();
        assert_eq!(overflow.message, "integer overflow");
        let negate = Program::parse("f : Int → Int\nf(x) ← -x\n").unwrap();
        assert_eq!(
            differential(&negate, None, &[I(i64::MAX)]),
            Ok(I(-i64::MAX))
        );
        assert_eq!(
            differential(&negate, None, &[I(i64::MIN)])
                .unwrap_err()
                .message,
            "integer overflow"
        );
    }

    #[test]
    fn floats_keep_width_signed_zero_and_distinct_failures() {
        let f32v = |value: f32| Constant::F32(value.to_bits());
        let f64v = |value: f64| Constant::F64(value.to_bits());
        let divide = Program::parse("f : F64 × F64 → F64\nf(x, y) ← x / y\n").unwrap();
        assert_eq!(
            differential(&divide, None, &[f64v(-0.0), f64v(2.0)]),
            Ok(f64v(-0.0))
        );
        assert_eq!(
            differential(&divide, None, &[f64v(0.0), f64v(-0.0)])
                .unwrap_err()
                .message,
            "division by zero"
        );
        assert_eq!(
            differential(&divide, None, &[f64v(f64::MAX), f64v(0.5)])
                .unwrap_err()
                .message,
            "non-finite F64 value"
        );

        let single = Program::parse("f : F32 × F32 → F32\nf(x, y) ← -(x + y)\n").unwrap();
        assert_eq!(
            differential(&single, None, &[f32v(16_777_216.0), f32v(1.0)]),
            Ok(f32v(-16_777_216.0))
        );
        assert_eq!(
            differential(&single, None, &[f32v(0.0), f32v(0.0)]),
            Ok(f32v(-0.0))
        );
        assert_eq!(
            differential(&single, None, &[f32v(f32::MAX), f32v(f32::MAX)])
                .unwrap_err()
                .message,
            "non-finite F32 value"
        );

        let exact = Program::parse("f : F64 → F64\nf(x) ← x + 3\n").unwrap();
        assert_eq!(differential(&exact, None, &[f64v(2.5)]), Ok(f64v(5.5)));
        let explicit = Program::parse("f : Int → F64\nf(x) ← x → toF64\n").unwrap();
        assert_eq!(
            differential(&explicit, None, &[Constant::I64(i64::MAX)]),
            Ok(f64v(9_223_372_036_854_775_808.0))
        );

        for (raw, invalid) in [("inf", f64::INFINITY), ("NaN", f64::NAN)] {
            let failure = divide
                .scalars
                .as_ref()
                .unwrap()
                .run_ordered(&format!("{raw} 1"), false, None, true, false)
                .unwrap_err();
            assert_eq!(failure.class, FailureClass::Precondition);
            assert_eq!(failure.message, "argument 1: non-finite F64 value");
            divide
                .with_native_ssa(None, |module, id| {
                    let execution = eval::execute(
                        module,
                        id,
                        &[f64v(invalid).into(), f64v(1.0).into()],
                        &mut [],
                        eval::Limits::default(),
                    );
                    assert!(execution.blocks.is_empty());
                    assert_eq!(
                        execution.outcome,
                        Err(eval::EvalError::ArgumentType {
                            index: 0,
                            expected: crate::native_ssa::Type::F64,
                        })
                    );
                })
                .unwrap();
        }
    }

    #[test]
    fn nested_branches_and_short_circuiting_skip_dead_traps() {
        use Constant::{Bool as B, I64 as I};
        let nested = Program::parse(
            "f : Int → Int\nf(x) ← if x < 0 then (if quotient(1, x + 1) = 0 then 8 else 9) else x",
        )
        .unwrap();
        for (arg, expected) in [(0, 0), (-2, 9), (-3, 8), (i64::MIN, 8)] {
            assert_eq!(differential(&nested, None, &[I(arg)]), Ok(I(expected)));
        }
        assert_eq!(
            differential(&nested, None, &[I(-1)]).unwrap_err().message,
            "division by zero"
        );

        let logic = Program::parse(
            "f : Int → Bool\nf(n) ← n < 0 or (n > 0 and 1 < n <= 2 != quotient(n, n - 3))",
        )
        .unwrap();
        for (arg, expected) in [(-1, true), (0, false), (1, false), (2, true), (3, false)] {
            assert_eq!(differential(&logic, None, &[I(arg)]), Ok(B(expected)));
        }
        let strict =
            Program::parse("f : Bool → Int\nf(flag) ← where(flag, quotient(1, 0), 1)").unwrap();
        assert_eq!(
            differential(&strict, None, &[B(false)])
                .unwrap_err()
                .message,
            "division by zero"
        );
    }

    #[test]
    fn unsupported_steps_refuse_even_in_dead_regions_and_possible_warnings_refuse() {
        for (source, operation, reason) in [
            (
                "f : Int → Int\nf(n) ← if true then n else toInt(toU8(n))",
                "toU8",
                "outside the native scalar subset",
            ),
            (
                "f : Int → F64\nf(n) ← n / 2",
                "divide",
                "could issue a precision warning",
            ),
        ] {
            let program = Program::parse(source).unwrap();
            let failure = program
                .with_native_ssa(None, |_, _| panic!("refused plan reached consumer"))
                .unwrap_err();
            assert_eq!(failure.class, FailureClass::UnsupportedTarget);
            assert_eq!(failure.operation.as_deref(), Some(operation));
            assert!(failure.message.contains(reason), "{}", failure.message);
        }
    }

    #[test]
    fn linked_failure_keeps_the_authored_operation_and_immediate_call() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let main = root.join("main.tes");
        let helper = root.join("helper.tes");
        fs::write(
            &main,
            "use helper (double)\nmain(x) : Int → Int ← double(x)\n",
        )
        .unwrap();
        fs::write(&helper, "pub double(x) : Int → Int ← x + x\n").unwrap();
        let linked = Project::load(&main).unwrap().link().unwrap();
        let program = linked.composite_program().unwrap();
        assert_eq!(
            differential(&program, Some(&linked), &[Constant::I64(4)]),
            Ok(Constant::I64(8))
        );
        let failure =
            differential(&program, Some(&linked), &[Constant::I64(i64::MAX)]).unwrap_err();
        assert_eq!(failure.declaration.unwrap().file, Some(helper));
        assert_eq!(failure.call.unwrap().file, Some(main));
    }

    #[test]
    fn linked_host_entry_is_refused_before_consuming_ssa() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main.tes");
        fs::write(
            &main,
            "use std.io (printOrFail as print)\nmain(x) : String → Unit ← print(x)\n",
        )
        .unwrap();
        let linked = Project::load(&main).unwrap().link().unwrap();
        let failure = linked
            .with_native_ssa(|_, _| panic!("must not consume an effectful plan"))
            .unwrap_err();
        assert_eq!(failure.class, FailureClass::UnsupportedTarget);
        assert_eq!(failure.target.as_deref(), Some(TARGET));
        assert_eq!(
            failure.message,
            "ordered host effects are not supported by native SSA"
        );
    }
}
