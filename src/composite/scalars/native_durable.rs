//! Emit one lexical Rust function for each segment of the checked entry.
use super::super::native::{CpuArtifact, Sites};
use super::{Kind, Plan, ScalarRust};
use crate::{ExecutionFailure, durable, modules::Linked};
use std::fmt::Write;

impl Plan {
    pub(crate) fn linked_durable_rust(
        &self,
        linked: &Linked,
        durable: &durable::Plan,
    ) -> Result<CpuArtifact, ExecutionFailure> {
        self.rust_mode(
            &Sites(Some(linked)),
            None,
            None,
            Some(durable),
            #[cfg(test)]
            None,
        )
        .map_err(|error| ExecutionFailure::unsupported_target("durable", "cpu", error))
    }

    pub(super) fn rust_durable_frames(
        &self,
        artifact: &mut CpuArtifact,
        sites: &Sites<'_>,
        durable: &durable::Plan,
    ) -> Result<(), String> {
        let schema = durable.schema();
        let mut suspensions: Vec<_> = schema
            .continuations()
            .keys()
            .map(|name| {
                (
                    name,
                    durable
                        .lowering(name)
                        .expect("checked lowering for each suspension"),
                )
            })
            .collect();
        suspensions.sort_by_key(|(_, frame)| frame.statement);
        let output_kinds: Vec<_> = self.output_kinds.iter().map(Kind::rust).collect();
        let entry_result = self.rust_entry_result();
        let entry_label = self.steps.len();
        let emit = ScalarRust {
            sites,
            readers: super::native_ssa::readers::Readers::new(self),
            structured: false,
            saved: true,
            #[cfg(test)]
            task_kernels: None,
        };
        let code = &mut artifact.rust;
        code.push_str(
            "\nuse crate::durable_frame::{self, FrameStep};\n\
             use std::collections::BTreeMap;\n",
        );
        let mut functions = String::new();
        for index in 0..=suspensions.len() {
            let start = if let Some(previous) = index.checked_sub(1) {
                let (_, frame) = suspensions[previous];
                writeln!(code, "fn resume_{previous}(slots: BTreeMap<String, serde_json::Value>) -> Result<FrameStep, NativeFailure> {{").unwrap();
                code.push_str("let mut warnings = Vec::new();\n");
                if self.inputs.is_empty() && !frame.live_slots.values().any(|&slot| slot == 0) {
                    code.push_str("let v0 = Scalar::Unit;\n");
                }
                for (name, slot) in &frame.live_slots {
                    let kind = self.slots[*slot].rust();
                    writeln!(
                        code,
                        "let v{slot} = durable_frame::restore(&slots, {name:?}, &{kind})?;"
                    )
                    .unwrap();
                }
                writeln!(code, "let v{} = Scalar::Unit;", frame.completion_slot).unwrap();
                frame.statement + 1
            } else {
                code.push_str(
                    "\npub fn start(raw: &str) -> Result<FrameStep, NativeFailure> {\n\
                               durable_frame::schema()?;\n",
                );
                self.rust_input(code, &output_kinds);
                self.rust_warnings(code);
                0
            };
            let next = suspensions.get(index);
            let end = next.map_or(self.steps.len(), |(_, frame)| frame.statement);
            if let Some(result) = entry_result {
                writeln!(code, "let v{result} = 'result{entry_label}: {{").unwrap();
            }
            self.rust_steps(
                start..end,
                code,
                &mut functions,
                &emit,
                entry_result.map(|_| entry_label),
            );
            if let Some((name, frame)) = next {
                let step = &self.steps[frame.statement];
                let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
                let fields = frame
                    .live_slots
                    .iter()
                    .map(|(name, slot)| format!("({name:?}, &v{slot})"))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    code,
                    "return durable_frame::park({name:?}, &v{}, &[{fields}], warnings, {site});",
                    frame.request_slot
                )
                .unwrap();
            } else if let Some(result) = entry_result {
                writeln!(code, "v{result}.clone()").unwrap();
            }
            if entry_result.is_some() {
                code.push_str("};\n");
            }
            // An early Result propagation can finish even a segment that
            // would otherwise park. Non-Result entries park unconditionally.
            if next.is_none() || entry_result.is_some() {
                self.rust_output(code, sites, &output_kinds, false);
                code.push_str("Ok(FrameStep::Complete { output, warnings })\n");
            }
            code.push_str("}\n");
        }
        code.push_str(
            "\npub fn resume(bytes: &[u8]) -> Result<FrameStep, NativeFailure> {\n\
             let state = durable_frame::decode(bytes)?;\n\
             match state.suspension.as_str() {\n",
        );
        for (index, (name, _)) in suspensions.iter().enumerate() {
            writeln!(code, "{name:?} => resume_{index}(state.slots),").unwrap();
        }
        code.push_str("_ => Err(Site::new(\"resume\").fail(FailureClass::Diagnostic, \"unknown durable suspension\")),\n}\n}\n");
        code.push_str(&functions);
        let constants = super::share_constants(code, false);
        writeln!(code, "{constants}\n}}").unwrap();

        artifact.include(
            "durable_continuation_codec",
            &[
                "\nmod continuation_codec {\n",
                include_str!("../../durable/codec.rs"),
                "\n}\n",
            ],
        );
        artifact.include("durable_native_frame", &[
            "\nmod durable_frame {\n",
            include_str!("../../durable/native_frame.rs"),
            "\n}\npub use durable_frame::{FrameStep, validate_state};\npub use scalar::{start, resume};\n",
        ]);
        let manifest = serde_json::to_string(schema).map_err(|error| error.to_string())?;
        writeln!(
            artifact.rust,
            "const COMPILED_MANIFEST: &[u8] = {manifest:?}.as_bytes();\npub const SCHEMA_IDENTITY: &str = {:?};",
            schema.schema_identity(),
        ).unwrap();
        let program = blake3::hash(artifact.rust.as_bytes());
        writeln!(
            artifact.rust,
            "pub const PROGRAM_IDENTITY: &str = \"tessera.durable_native/1:{program}\";"
        )
        .unwrap();
        writeln!(
            artifact.rust,
            "const TIMER_ORDER: &[&str] = &{:?};",
            suspensions.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        )
        .unwrap();
        artifact.include(
            "durable_frame_upgrade",
            &[
                "\n#[allow(dead_code)]\nmod frame_upgrade {\n",
                include_str!("../../durable/frame_upgrade.rs"),
                "\n}\n",
            ],
        );
        Ok(())
    }
}
