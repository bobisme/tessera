//! Emit lexical Rust blocks for ordered callbacks and Result propagation.
use super::super::native::Sites;
use super::{
    Block, Interpolation, Kind, Plan, Repeat, Repetition, ScalarOp, Sum, native_effects, streams,
};
use std::collections::BTreeSet;
use std::fmt::Write;

impl Plan {
    pub(super) fn rust_control(
        &self,
        i: usize,
        code: &mut String,
        functions: &mut String,
        sites: &Sites<'_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        match &step.op {
            ScalarOp::Sum(op) => match op {
                Sum::None => code.push_str("Scalar::Option(None)"),
                Sum::Some => write!(code, "Scalar::Option(Some(v{src}.clone().into()))").unwrap(),
                Sum::Ok => write!(code, "Scalar::ok(v{src}.clone())").unwrap(),
                Sum::Err => write!(code, "Scalar::Result(Err(v{src}.clone().into()))").unwrap(),
                Sum::GetOr(id) => write!(code,
                    "{{ let Scalar::Option(value) = &v{src} else {{ unreachable!() }}; value.as_deref().unwrap_or(&v{id}).clone() }}"
                ).unwrap(),
                Sum::Discard => code.push_str("Scalar::Unit"),
                Sum::Propagate => {
                    let label = boundary.expect("typed propagation has a result boundary");
                    write!(code,
                        "match &v{src} {{ Scalar::Result(Ok(value)) => value.as_ref().clone(), Scalar::Result(Err(_)) => break 'result{label} v{src}.clone(), _ => unreachable!() }}"
                    ).unwrap();
                }
            },
            ScalarOp::Boundary(body) => {
                writeln!(code, "'result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                write!(code, "v{}.clone()\n}}", body.result).unwrap();
            }
            ScalarOp::MapErr { input, mapper } => {
                writeln!(code, "if let Scalar::Result(Err(error)) = &v{src} {{ let v{input} = error.as_ref().clone();").unwrap();
                writeln!(code, "let mapped = 'result{i}: {{").unwrap();
                self.rust_steps(mapper.steps.clone(), code, functions, sites, Some(i));
                write!(code, "v{}.clone()\n}};\nScalar::Result(Err(mapped.into()))\n}} else {{ v{src}.clone() }}", mapper.result).unwrap();
            }
            ScalarOp::Map { item, body, .. } => {
                writeln!(code, "{{ let items = value_ops::linear_items(&v{src}); let mut output = Vec::with_capacity(items.len());\nfor item in items {{ let v{item} = item.clone();\noutput.push('result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                write!(code, "v{}.clone()\n}});\n}}\nScalar::Seq(output.into())\n}}", body.result).unwrap();
            }
            ScalarOp::TryFold { seed, arguments: [state, item], body } => {
                let kind = self.slots[*seed].rust();
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                writeln!(code, "'fold{i}: {{ let mut state = v{seed}.clone();\nfor item in value_ops::linear_items(&v{src}) {{ let v{state} = state; let v{item} = item.clone();").unwrap();
                writeln!(code, "let result = 'result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                writeln!(code, "v{}.clone()\n}};", body.result).unwrap();
                write!(code, "match &result {{
                    Scalar::Result(Ok(next)) => {{
                        check_value(next, &{kind}).map_err(|e| {site}.fail(FailureClass::Postcondition, e))?;
                        state = next.as_ref().clone();
                    }}
                    Scalar::Result(Err(_)) => break 'fold{i} result,
                    _ => unreachable!(),
                }}
                }}
                Scalar::ok(state)
                }}").unwrap();
            }
            ScalarOp::Repeat(repeat) => self.rust_repeat(i, repeat, code, functions, sites, boundary),
            ScalarOp::Transition { stop } => {
                write!(code, "Scalar::Transition {{ stop: {stop}, state: v{src}.clone().into() }}").unwrap();
            }
            ScalarOp::Interpolate(parts) => {
                code.push_str("{ let mut text = String::new();\n");
                for part in parts {
                    match part {
                        Interpolation::Text(literal) => writeln!(code, "text.push_str({literal:?});"),
                        Interpolation::Value(id) => writeln!(code, "value_ops::interpolate(&mut text, &v{id});"),
                    }.unwrap();
                }
                code.push_str("Scalar::String(text.into())\n}");
            }
            _ => unreachable!("native control operation"),
        }
    }

    fn rust_repeat(
        &self,
        i: usize,
        repeat: &Repeat,
        code: &mut String,
        functions: &mut String,
        sites: &Sites<'_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
        let scan = repeat.kind == Repetition::Scan;
        let while_loop = repeat.kind == Repetition::FoldWhile;
        code.push_str("{\n");
        if repeat.kind == Repetition::Iterate {
            writeln!(code, "let Scalar::Int(count) = v{src} else {{ unreachable!() }};\nlet count = u64::try_from(count).map_err(|_| {site}.fail(FailureClass::Precondition, \"iterate count must be nonnegative\"))?;").unwrap();
        } else {
            writeln!(code, "let Scalar::Int(count) = v{src}.length() else {{ unreachable!() }}; let count = count as u64;").unwrap();
        }
        if let Some(seed) = repeat.seed {
            writeln!(code, "let mut state = v{seed}.clone();").unwrap();
        }
        if scan {
            code.push_str("let mut prefixes = Vec::new();\n");
        }
        code.push_str("for index in 0..count {\n");
        if let Some(state) = repeat.state {
            writeln!(code, "let v{state} = state;").unwrap();
        }
        if let Some(item) = repeat.item {
            writeln!(code, "let v{item} = value_ops::major_item(&v{src}, index as usize).expect(\"in-bounds loop item\");").unwrap();
        }
        self.rust_steps(repeat.body.steps.clone(), code, functions, sites, boundary);
        let result = repeat.body.result;
        if let Some(seed) = repeat.seed {
            let actual = if while_loop {
                writeln!(code, "let Scalar::Transition {{ stop, state: next }} = &v{result} else {{ unreachable!() }};\nlet next = next.as_ref();").unwrap();
                let Kind::Transition(actual) = &self.slots[result] else {
                    unreachable!()
                };
                actual
            } else {
                writeln!(code, "let next = &v{result};").unwrap();
                &self.slots[result]
            };
            if &self.slots[seed] != actual {
                writeln!(code, "check_value(next, &{}).map_err(|e| {site}.fail(FailureClass::Precondition, e))?;", self.slots[seed].rust()).unwrap();
            }
            code.push_str("state = next.clone();\n");
        }
        if scan {
            code.push_str("prefixes.push(state.clone());\n");
        }
        if while_loop {
            code.push_str("if *stop { break; }\n");
        }
        let output = match repeat.kind {
            Repetition::Scan => "Scalar::Seq(prefixes.into())",
            Repetition::For => "Scalar::Unit",
            _ => "state",
        };
        write!(code, "}}\n{output}\n}}").unwrap();
    }

    pub(super) fn rust_match(
        &self,
        i: usize,
        code: &mut String,
        functions: &mut String,
        sites: &Sites<'_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        let ScalarOp::Match(branch) = &step.op else {
            unreachable!("native match operation");
        };
        let start = branch.blocks[0].steps.start;
        // Large expanded packages otherwise produce a single Rust function
        // with thousands of owned temporaries and unwind paths. Keep large
        // self-contained matches in separate optimization units.
        let outline = self.steps.len() > 4096
            && i - start >= 64
            && !self.steps[start..i].iter().any(|step| {
                matches!(
                    step.op,
                    ScalarOp::Sum(Sum::Propagate) | ScalarOp::Argument(_)
                )
            });
        let mut function = String::new();
        let body_code = if outline {
            let block = Block {
                steps: start..i,
                result: src,
            };
            let captures: BTreeSet<_> = streams::captures(&block, &self.steps[start..i])
                .chain(
                    branch
                        .blocks
                        .iter()
                        .map(|arm| arm.result)
                        .filter(|&id| id <= start),
                )
                .collect();
            write!(code, "match_{i}(&mut warnings").unwrap();
            write!(
                function,
                "#[inline(never)]\nfn match_{i}(mut warnings: &mut Vec<String>"
            )
            .unwrap();
            if self.steps[start..i]
                .iter()
                .any(|step| native_effects::supports(&step.op))
            {
                code.push_str(", host");
                function.push_str(", mut host: &mut crate::modules::Bindings<'_>");
            }
            for id in captures {
                write!(code, ", v{id}.clone()").unwrap();
                write!(function, ", v{id}: Scalar").unwrap();
            }
            code.push_str(")?");
            function.push_str(") -> Result<Scalar, NativeFailure> { Ok(");
            &mut function
        } else {
            code
        };
        writeln!(body_code, "'match{i}: {{").unwrap();
        for (arm, [guard, body]) in branch.arms.iter().zip(branch.blocks.as_chunks::<2>().0) {
            writeln!(
                body_code,
                "if {} {{",
                arm.pattern.rust_test(&format!("(&v{src})"))
            )
            .unwrap();
            self.rust_steps(guard.steps.clone(), body_code, functions, sites, boundary);
            if arm.guarded {
                writeln!(body_code, "if v{}.boolean() {{", guard.result).unwrap();
            }
            self.rust_steps(body.steps.clone(), body_code, functions, sites, boundary);
            writeln!(body_code, "break 'match{i} v{}.clone();\n}}", body.result).unwrap();
            if arm.guarded {
                body_code.push_str("}\n");
            }
        }
        body_code.push_str("unreachable!(\"checked exhaustive match\")\n}");
        if outline {
            function.push_str(") }\n");
            functions.push_str(&function);
        }
    }
}
