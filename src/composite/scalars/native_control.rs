//! Emit lexical Rust blocks for ordered callbacks and Result propagation.
use super::{
    Block, FailureClass, Interpolation, Kind, Plan, Repeat, Repetition, ScalarOp, ScalarRust, Sum,
    native_effects, streams,
};
use super::repetition::{NEGATIVE_START, NOT_SMALLER};
use std::collections::BTreeSet;
use std::fmt::Write;

impl Plan {
    pub(super) fn rust_control(
        &self,
        i: usize,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        let structured = sites.structured;
        let borrowed = self.rust_borrows(i, structured);
        let kind = &self.slots[i + 1];
        match &step.op {
            ScalarOp::Sum(op) => match op {
                Sum::None => code.push_str("Scalar::Option(None)"),
                Sum::Some => write!(code, "Scalar::Option(Some({}.into()))", self.rust_value(src)).unwrap(),
                Sum::Ok => write!(code, "Scalar::ok({})", self.rust_value(src)).unwrap(),
                Sum::Err => write!(code, "Scalar::Result(Err({}.into()))", self.rust_value(src)).unwrap(),
                Sum::GetOr(id) => {
                    let case = if matches!(self.slots[src], Kind::Result(..)) { "Result" } else { "Option" };
                    write!(code,
                        "{{ let Scalar::{case}(value) = &v{src} else {{ unreachable!() }}; value.as_deref().unwrap_or(&v{id}).clone() }}"
                    ).unwrap();
                }
                Sum::Discard => code.push_str("Scalar::Unit"),
                Sum::Must => {
                    let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                    write!(code,
                        "match &v{src} {{ Scalar::Option(Some(value)) | Scalar::Result(Ok(value)) => {}, other => return Err({{ \
                         let mut text = String::from(\"must: \"); let mut class = FailureClass::Precondition; \
                         if let Scalar::Result(Err(error)) = other {{ \
                         if matches!(error.as_ref(), Scalar::IoError(_)) {{ class = FailureClass::HostOperation; }} \
                         value_ops::interpolate(&mut text, error); }} else {{ text.push_str(\"there is no value\"); }} \
                         {site}.fail(class, text) }}) }}",
                        super::rust_copy("value.as_ref()".into(), borrowed, kind)
                    ).unwrap();
                }
                Sum::Propagate => {
                    let label = boundary.expect("typed propagation has a result boundary");
                    write!(code,
                        "match &v{src} {{ Scalar::Result(Ok(value)) => {}, Scalar::Result(Err(_)) => break 'result{label} v{src}.clone(), _ => unreachable!() }}",
                        super::rust_copy("value.as_ref()".into(), borrowed, kind)
                    ).unwrap();
                }
            },
            ScalarOp::Boundary(body) => {
                writeln!(code, "'result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                write!(code, "{}\n}}", self.rust_result(body, structured)).unwrap();
            }
            ScalarOp::Contract { predicate, result } => {
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                let (class, message) = if result.is_some() {
                    (FailureClass::Postcondition, "postcondition was false")
                } else {
                    (FailureClass::Precondition, "precondition was false")
                };
                // Catch checked failures from the predicate alone. Its own
                // Result boundaries still handle modeled errors internally.
                code.push_str("{\nlet holds = (|| -> Result<bool, NativeFailure> {\n");
                self.rust_steps(predicate.steps.clone(), code, functions, sites, None);
                writeln!(
                    code,
                    "Ok(v{}.boolean())\n}})().map_err(|e| e.in_predicate({site}))?;",
                    predicate.result
                ).unwrap();
                write!(code, "if !holds {{ return Err({site}.fail(FailureClass::{class:?}, {message:?})); }}\nScalar::Unit\n}}").unwrap();
            }
            ScalarOp::WithFile { scope, body } => {
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                writeln!(code, "ordered::with_file(host, &v{src}, {site}, |host, file_{scope}| {{\nlet result = 'result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                write!(code, "{}\n}};\nOk(result)\n}})?", self.rust_result(body, structured)).unwrap();
            }
            ScalarOp::MapErr { input, mapper } => {
                writeln!(code, "if let Scalar::Result(Err(error)) = &v{src} {{ let v{input} = error.as_ref().clone();").unwrap();
                writeln!(code, "let mapped = 'result{i}: {{").unwrap();
                self.rust_steps(mapper.steps.clone(), code, functions, sites, Some(i));
                write!(code, "{}\n}};\nScalar::Result(Err(mapped.into()))\n}} else {{ v{src}.clone() }}", self.rust_result(mapper, structured)).unwrap();
            }
            ScalarOp::Map { item, body, .. } => {
                let bind = if structured { "item.clone()" } else { "item" };
                writeln!(code, "{{ let items = value_ops::linear_items(&v{src}); let mut output = Vec::with_capacity(items.len());\nfor item in items {{ let v{item} = {bind};\noutput.push('result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                write!(code, "{}\n}});\n}}\nScalar::Seq(output.into())\n}}", self.rust_result(body, structured)).unwrap();
            }
            ScalarOp::TryFold { seed, arguments: [state, item], body } => {
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                let check = super::rust_check_from(
                    self.slots[body.result].ok_or_self(),
                    "next",
                    &self.slots[*seed],
                    &format!("{site}.fail(FailureClass::Postcondition, e)"),
                );
                let bind = if structured { "item.clone()" } else { "item" };
                writeln!(code, "'fold{i}: {{ let mut state = v{seed}.clone();\nfor item in value_ops::linear_items(&v{src}) {{ let v{state} = state; let v{item} = {bind};").unwrap();
                writeln!(code, "let result = 'result{i}: {{").unwrap();
                self.rust_steps(body.steps.clone(), code, functions, sites, Some(i));
                writeln!(code, "{}\n}};", self.rust_result(body, structured)).unwrap();
                write!(code, "match result {{
                    Scalar::Result(Ok(result)) => {{
                        let next = result.as_ref();
                        {check}
                        state = Arc::unwrap_or_clone(result);
                    }}
                    error @ Scalar::Result(Err(_)) => break 'fold{i} error,
                    _ => unreachable!(),
                }}
                }}
                Scalar::ok(state)
                }}").unwrap();
            }
            ScalarOp::Repeat(repeat) => self.rust_repeat(i, repeat, code, functions, sites, boundary),
            ScalarOp::Shrinks(previous) => {
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                let fail = format!("{site}.fail(FailureClass::Precondition,");
                writeln!(code, "{{ let (Scalar::Int(size), Scalar::Int(previous)) = (&v{src}, &v{previous}) else {{ unreachable!() }};").unwrap();
                writeln!(code, "if *previous < 0 && *size < 0 {{ return Err({fail} {NEGATIVE_START:?})); }}").unwrap();
                writeln!(code, "if *previous >= 0 && (*size < 0 || size >= previous) {{ return Err({fail} format!(\"{NOT_SMALLER} {{previous}} → {{size}}\"))); }}").unwrap();
                code.push_str("Scalar::Int(size.clone()) }");
            }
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
        sites: &ScalarRust<'_, '_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
        let scan = matches!(repeat.kind, Repetition::Scan | Repetition::SegmentScan);
        let segmented = repeat.kind.segmented();
        let fuel = repeat.kind == Repetition::LoopFuel;
        let while_loop = repeat.kind.takes_transition();
        if fuel {
            writeln!(code, "'fuel{i}: {{").unwrap();
        } else {
            code.push_str("{\n");
        }
        if let Some(offsets) = repeat.offsets {
            writeln!(code, "let items = value_ops::linear_items(&v{src});\nlet offsets = value_ops::linear_items(&v{offsets});\nif !value_ops::valid_segment_offsets(offsets, items.len()) {{ return Err({site}.fail(FailureClass::Precondition, \"expected valid segment offsets\")); }}").unwrap();
            let capacity = if scan {
                "items.len()"
            } else {
                "offsets.len() - 1"
            };
            writeln!(code, "let mut prefixes = Vec::with_capacity({capacity});\nlet mut start = 0;\nfor end in offsets[1..].iter().map(|value| value_ops::segment_offset(value).unwrap()) {{").unwrap();
        } else if repeat.size.is_some() {
            writeln!(code, "let count = u64::MAX;\nlet mut size = v{src}.clone();").unwrap();
        } else if repeat.kind.takes_count() {
            let count = if fuel {
                "loopFuel budget"
            } else {
                "iterate count"
            };
            writeln!(code, "let Scalar::Int(count) = v{src}.clone() else {{ unreachable!() }};\nlet count = u64::try_from(count).map_err(|_| {site}.fail(FailureClass::Precondition, \"{count} must be nonnegative\"))?;").unwrap();
        } else {
            writeln!(code, "let Scalar::Int(count) = v{src}.length() else {{ unreachable!() }}; let count = count as u64;").unwrap();
        }
        if let Some(seed) = repeat.seed {
            writeln!(code, "let mut state = v{seed}.clone();").unwrap();
        }
        if scan && !segmented {
            code.push_str("let mut prefixes = Vec::new();\n");
        }
        if segmented {
            code.push_str("for item in &items[start..end] {\n");
        } else {
            code.push_str("for index in 0..count {\n");
        }
        if let Some(state) = repeat.state {
            writeln!(code, "let v{state} = state;").unwrap();
        }
        if let Some((previous, _)) = repeat.size {
            writeln!(code, "let v{previous} = size;").unwrap();
        }
        if let Some(item) = repeat.item {
            if segmented {
                let bind = if sites.structured {
                    "item.clone()"
                } else {
                    "item"
                };
                writeln!(code, "let v{item} = {bind};").unwrap();
            } else {
                writeln!(code, "let v{item} = value_ops::major_item(&v{src}, index as usize).expect(\"in-bounds loop item\");").unwrap();
            }
        }
        self.rust_steps(repeat.body.steps.clone(), code, functions, sites, boundary);
        let result = repeat.body.result;
        if let Some(seed) = repeat.seed {
            writeln!(
                code,
                "let result = {};",
                self.rust_result(&repeat.body, sites.structured)
            )
            .unwrap();
            let actual = if while_loop {
                writeln!(code, "let Scalar::Transition {{ stop, state: result }} = result else {{ unreachable!() }};\nlet next = result.as_ref();").unwrap();
                let Kind::Transition(actual, last) = &self.slots[result] else {
                    unreachable!()
                };
                [Some(actual.as_ref()), Some(last.as_ref())]
            } else {
                code.push_str("let next = &result;\n");
                [Some(&self.slots[result]), None]
            };
            let state = &self.slots[seed];
            let unlike = |kind: Option<&Kind>| kind.is_some_and(|kind| kind != state);
            // A Stop of another type has nothing to compare with.
            let (next, last) = (
                unlike(actual[0]),
                unlike(actual[1]) && actual[1].is_some_and(|kind| state.accepts(kind)),
            );
            if next || last {
                let failure = format!("{site}.fail(FailureClass::Precondition, e)");
                let check = super::rust_check("next", state, &failure);
                if while_loop && next != last {
                    writeln!(code, "if {}stop {{ {check} }}", if next { "!" } else { "" }).unwrap();
                } else {
                    code.push_str(&check);
                }
            }
            code.push_str(if while_loop {
                "state = Arc::unwrap_or_clone(result);\n"
            } else {
                "state = result;\n"
            });
        }
        if scan {
            code.push_str("prefixes.push(state.clone());\n");
        }
        if fuel {
            writeln!(code, "if stop {{ break 'fuel{i} Scalar::ok(state); }}").unwrap();
        } else if while_loop {
            code.push_str("if stop { break; }\n");
            if let Some((_, now)) = repeat.size {
                writeln!(code, "size = v{now}.clone();").unwrap();
            }
        }
        code.push_str("}\n");
        if segmented {
            if !scan {
                code.push_str("prefixes.push(state);\n");
            }
            code.push_str("start = end;\n}\n");
        }
        let output = match repeat.kind {
            Repetition::Scan | Repetition::SegmentScan | Repetition::SegmentReduce => {
                "Scalar::Seq(prefixes.into())"
            }
            Repetition::For => "Scalar::Unit",
            Repetition::LoopFuel => "Scalar::Result(Err(state.into()))",
            _ => "state",
        };
        write!(code, "{output}\n}}").unwrap();
    }

    pub(super) fn rust_match(
        &self,
        i: usize,
        code: &mut String,
        functions: &mut String,
        sites: &ScalarRust<'_, '_>,
        boundary: Option<usize>,
    ) {
        let step = &self.steps[i];
        let src = step.src;
        let ScalarOp::Match(branch) = &step.op else {
            unreachable!("native match operation");
        };
        let start = branch.blocks[0].steps.start;
        let size = i - start;
        let steps = &self.steps[start..i];
        // Large matches in synchronous host programs can dominate compilation
        // even below the expanded-package threshold. Keep pure plans on their
        // existing outlining policy.
        let outline = size >= 64
            && !self.native_tasks()
            && !steps
                .iter()
                .any(|step| matches!(step.op, ScalarOp::Argument(_) | ScalarOp::ReadUpTo { .. }))
            && ((self.steps.len() > 4096
                && !steps
                    .iter()
                    .any(|step| matches!(step.op, ScalarOp::Sum(Sum::Propagate))))
                || (size >= 256
                    && self
                        .steps
                        .iter()
                        .any(|step| native_effects::supports(&step.op))
                    && !self.match_propagates_outside(start..i)));
        let mut function = String::new();
        let body_code = if outline {
            let block = Block {
                steps: start..i,
                result: src,
            };
            let captures: BTreeSet<_> = streams::captures(&block, steps)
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
            if steps.iter().any(|step| native_effects::supports(&step.op)) {
                code.push_str(", host");
                function.push_str(", mut host: &mut crate::modules::Bindings<'_>");
            }
            for id in captures {
                write!(code, ", &v{id}").unwrap();
                write!(function, ", v{id}: &Scalar").unwrap();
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
            let result = self.rust_result(body, sites.structured);
            writeln!(body_code, "break 'match{i} {result};\n}}").unwrap();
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

    fn match_propagates_outside(&self, range: std::ops::Range<usize>) -> bool {
        let mut end = range.end;
        while end > range.start {
            let i = end - 1;
            end = match &self.steps[i].op {
                ScalarOp::Sum(Sum::Propagate) => return true,
                // These emit their own 'result label around the entire body.
                ScalarOp::Boundary(body)
                | ScalarOp::MapErr { mapper: body, .. }
                | ScalarOp::Map { body, .. }
                | ScalarOp::TryFold { body, .. }
                | ScalarOp::WithFile { body, .. } => body.steps.start,
                _ => i,
            };
        }
        false
    }
}
