//! Synchronous machine kernels within ordered task frames. Task-owned values
//! remain in Rust slots; a machine call may borrow them only until it returns.
use super::*;
use crate::native_ssa::{Compare, Effect, Op, Terminator, text::Helper};
use std::{collections::BTreeMap, fmt::Write};

#[derive(Clone, Copy)]
enum Kernel {
    Length,
    Checked(Math, usize, Beyond),
}

struct Call {
    id: FunctionId,
    kernel: Kernel,
    failure: SiteId,
}

pub(crate) struct TaskKernels {
    pub(crate) module: Module,
    pub(crate) contracts: Contracts,
    calls: BTreeMap<usize, Call>,
}

impl Plan {
    pub(crate) fn task_kernels(&self) -> Result<TaskKernels, ExecutionFailure> {
        let refuse = || {
            unsupported(
                "entry",
                "expected structured tasks with a supported native kernel",
            )
        };
        if !self
            .steps
            .iter()
            .any(|step| matches!(step.op, ScalarOp::Task(..) | ScalarOp::TaskGroup(_)))
        {
            return Err(refuse());
        }
        let mut kernels = TaskKernels {
            module: Module::default(),
            contracts: Contracts::default(),
            calls: BTreeMap::new(),
        };
        for (index, step) in self.steps.iter().enumerate() {
            if self.folds.value(index + 1).is_some() {
                continue;
            }
            let kernel = match step.op {
                ScalarOp::Text(super::super::TextOp::Length, _)
                    if self.slots[step.src] == Kind::String =>
                {
                    Kernel::Length
                }
                ScalarOp::Binary(..) => {
                    let Ok(Operation::Binary {
                        rhs,
                        op:
                            BinaryOp::Math {
                                op: op @ (Math::Add | Math::Sub | Math::Mul),
                                ty: Type::I64,
                                promote: [false, false],
                                narrow: false,
                                beyond,
                            },
                    }) = self.native_step(index, step, false, false, false, false)
                    else {
                        continue;
                    };
                    Kernel::Checked(op, rhs, beyond)
                }
                _ => continue,
            };
            kernels.add(index, step, kernel).map_err(invalid_ssa)?;
        }
        if kernels.calls.is_empty() {
            return Err(refuse());
        }
        Ok(kernels)
    }
}

impl TaskKernels {
    pub(crate) fn length_kernel(&self) -> Option<FunctionId> {
        self.calls
            .values()
            .find_map(|call| matches!(call.kernel, Kernel::Length).then_some(call.id))
    }

    fn add(
        &mut self,
        index: usize,
        step: &Step,
        kernel: Kernel,
    ) -> Result<(), crate::native_ssa::Error> {
        let (params, modes, effects, class, message) = match kernel {
            Kernel::Length => (
                vec![Type::TEXT],
                vec![Param::Read],
                [Effect::ReadMemory].into_iter().collect(),
                crate::FailureClass::Precondition,
                "invalid UTF-8 runtime input",
            ),
            Kernel::Checked(_, _, beyond) => (
                vec![Type::I64; 2],
                vec![Param::Scalar; 2],
                Default::default(),
                beyond.class(step.op.failure_class()),
                beyond.says("integer overflow"),
            ),
        };
        let helper = match kernel {
            Kernel::Length => Some(Helper::Length.declare(&mut self.module, &mut self.contracts)?),
            Kernel::Checked(..) => None,
        };
        let origin = self.module.add_origin(Origin {
            graph_slot: Some(index + 1),
            operation: step.origin.clone(),
            inlined_at: step.call.iter().cloned().collect(),
        });
        let metadata = Metadata {
            origin: Some(origin),
            reason: None,
        };
        let failure = self.module.add_failure_site(FailureSite {
            class,
            operation: step.op.name().into(),
            message: Some(message.into()),
            origin: Some(origin),
        })?;
        let id = self.module.declare(
            format!("task_step_{index}"),
            Signature {
                params,
                results: vec![Type::I64],
                effects,
                can_fail: true,
            },
        )?;
        self.contracts.insert(
            id,
            Contract {
                params: modes,
                results: vec![ResultMode::Scalar],
            },
        );
        self.module.define(id, metadata.clone(), |builder| {
            let mut block = builder.entry();
            let args = builder.params(block)?.to_vec();
            let value = if let Some(helper) = helper {
                let result = builder.emit(block, Op::Call(helper, args), metadata.clone())?;
                let zero = builder.emit(block, Op::Const(Constant::I64(0)), metadata.clone())?[0];
                let invalid = builder.emit(
                    block,
                    Op::Compare(Compare::Ne, result[1], zero),
                    metadata.clone(),
                )?[0];
                lower::guard(builder, &mut block, invalid, failure, &metadata)?;
                result[0]
            } else {
                let Kernel::Checked(op, ..) = kernel else {
                    unreachable!()
                };
                let result =
                    builder.emit(block, Op::Checked(op, args[0], args[1]), metadata.clone())?;
                lower::guard(builder, &mut block, result[1], failure, &metadata)?;
                result[0]
            };
            builder.terminate(block, Terminator::Return(vec![value]), metadata.clone())
        })?;
        self.calls.insert(
            index,
            Call {
                id,
                kernel,
                failure,
            },
        );
        Ok(())
    }

    pub(in crate::composite::scalars) fn declare_calls(&self, code: &mut String) {
        code.push_str("unsafe extern \"C\" {\n");
        for call in self.calls.values() {
            let id = call.id.0;
            writeln!(
                code,
                "fn tessera_fn_{id}(args: *const u64, out: *mut u64, failure: *mut u64) -> u32;"
            )
            .unwrap();
        }
        code.push_str("}\n");
    }

    pub(in crate::composite::scalars) fn emit_call(
        &self,
        index: usize,
        code: &mut String,
        site: &str,
        step: &Step,
    ) -> bool {
        let Some(call) = self.calls.get(&index) else {
            return false;
        };
        let id = call.id.0;
        let source = step.src;
        let failure = &self.module.failure_sites[call.failure.0];
        let message = failure
            .message
            .as_deref()
            .expect("static task kernel diagnostic");
        let class = failure.class;
        let site_id = call.failure.0;
        // The owning Rust slot stays in scope for the whole synchronous call.
        // No task-runtime or host-binding pointer is passed to the object.
        code.push_str("{ ");
        match call.kernel {
            Kernel::Length => write!(code, "let Scalar::String(text) = &v{source} else {{ unreachable!() }}; let args = [text.as_ptr() as u64, text.len() as u64]; ").unwrap(),
            Kernel::Checked(_, rhs, _) => write!(code, "let (Scalar::Int(lhs), Scalar::Int(rhs)) = (&v{source}, &v{rhs}) else {{ unreachable!() }}; let args = [*lhs as u64, *rhs as u64]; ").unwrap(),
        }
        writeln!(code, "let mut out = 0; let mut failure = [0; 3];
            match unsafe {{ tessera_fn_{id}(args.as_ptr(), &mut out, failure.as_mut_ptr()) }} {{
                0 => Ok(Scalar::Int(out as i64)),
                1 if failure == [{site_id}, 0, 0] => Err({site}.fail(FailureClass::{class:?}, {message:?}).with_display_line({})),
                _ => Err({site}.fail(FailureClass::HostAbort, \"invalid native task kernel status\")),
            }}? }};", step.line).unwrap();
        true
    }

    pub(crate) fn include_runtime(&self, artifact: &mut crate::composite::CpuArtifact) {
        if self.length_kernel().is_some() {
            const LAYOUT: &str = "#[path = \"bytes_layout.rs\"]\nmod bytes_layout;\n";
            let runtime = include_str!("../../../../runtime/native_cpu/utf8_v1.rs");
            let (before, after) = runtime.split_once(LAYOUT).expect("the layout module");
            artifact.include(
                "native_task_utf8",
                &[
                    "\nmod task_utf8 {\n",
                    before,
                    "mod bytes_layout {\n",
                    include_str!("../../../../runtime/native_cpu/bytes_layout.rs"),
                    "}\n",
                    after,
                    "\n}\n",
                ],
            );
        }
    }
}
