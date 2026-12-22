use super::*;
use crate::composite::native::{CpuArtifact, Sites};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(untagged)]
enum Group {
    Input(String),
    Record(Vec<(String, Group)>),
}

impl From<Group> for InputGroup {
    fn from(group: Group) -> Self {
        match group {
            Group::Input(name) => Self::Input(name),
            Group::Record(fields) => Self::Record(
                fields
                    .into_iter()
                    .map(|(name, group)| (name, group.into()))
                    .collect(),
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Training {
    inputs: Group,
    objective: String,
    parameters: Vec<Vec<String>>,
    #[serde(default)]
    ties: Vec<Vec<Vec<String>>>,
}

fn paths(paths: &[Vec<String>]) -> Vec<Vec<&str>> {
    paths
        .iter()
        .map(|path| path.iter().map(String::as_str).collect())
        .collect()
}

impl Program {
    /// Compile a checked grouped AdamW application. `configuration` is only
    /// consumed at build time: no schema or graph interpretation is needed
    /// to execute the resulting binary.
    pub fn linked_cpu_training_artifact(
        &self,
        configuration: &str,
        linked: &crate::modules::Linked,
    ) -> Result<CpuArtifact, ExecutionFailure> {
        let Training {
            inputs,
            objective,
            parameters,
            ties,
        } = serde_json::from_str(configuration).map_err(|error| {
            ExecutionFailure::new(
                FailureClass::Diagnostic,
                "grouped_training",
                error.to_string(),
            )
        })?;
        let paths_by_tie = ties.iter().map(|tie| paths(tie)).collect::<Vec<_>>();
        let tie_refs = paths_by_tie
            .iter()
            .map(|tie| tie.iter().map(Vec::as_slice).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let ties = tie_refs
            .iter()
            .map(|paths| ParameterTie { paths })
            .collect::<Vec<_>>();
        let parameters = paths(&parameters);
        let parameters = parameters.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let group = self.group_inputs_with_ties(&inputs.into(), &ties)?;
        let request = group.gradients(&objective, &parameters)?;
        Ok(request.emit_training(&Sites(Some(linked))))
    }
}

fn schema(layout: &Layout<usize>) -> String {
    match layout {
        Layout::Leaf(i) => format!("Schema::Leaf({i})"),
        Layout::Record(fields) => {
            let fields = fields
                .iter()
                .map(|(key, child)| format!("({key:?}, {})", schema(child)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Schema::Record(&[{fields}])")
        }
        Layout::Tuple(_) => unreachable!("group layouts contain records only"),
    }
}

impl GroupedGradient<'_, '_> {
    fn emit_training(&self, sites: &Sites<'_>) -> CpuArtifact {
        let plan = self.group.plan;
        let mut artifact = CpuArtifact::default();
        artifact
            .rust
            .push_str("#![allow(dead_code, unused_imports, unused_macros, unused_variables)]\n");
        artifact.checked_stdio();
        artifact.array_view();
        artifact.include_shared(true);
        artifact.include(
            "training_json_io",
            &[
                "\nmod json {\n",
                include_str!("../../scalars/json/lexical.rs"),
                "\nmod decode {\n",
                include_str!("../../scalars/json/decode.rs"),
                "\n}\nmod wire {\n",
                include_str!("../../scalars/json/native_input.rs"),
                "\n}\npub(crate) use wire::{Value, parse};\n}\n",
            ],
        );
        plan.rust_module(&mut artifact, true, sites, false, None, Some(self));
        artifact.include("grouped_shape_admission", &[include_str!("bind.rs")]);
        artifact.include("cpu_adamw", &[include_str!("adamw_math.rs")]);
        let batch = prune_layout(&self.group.layout, &|i| !self.targets.contains(&i))
            .unwrap_or_else(|| Layout::Record(Vec::new()));
        let code = &mut artifact.rust;
        let recipe = if plan.inputs[0].single {
            self.adamw_recipe(AdamWOptions::<f32>::default())
        } else {
            self.adamw_recipe(AdamWOptions::<f64>::default())
        };
        let shapes = plan
            .inputs
            .iter()
            .map(|input| format!("&{:?}", input.shape))
            .collect::<Vec<_>>()
            .join(", ");
        let ranges = plan
            .inputs
            .iter()
            .map(|input| input.range)
            .collect::<Vec<_>>();
        let indices = self.slots.iter().map(|slot| slot.input).collect::<Vec<_>>();
        let names = self
            .slots
            .iter()
            .map(|slot| slot.path.join("."))
            .collect::<Vec<_>>();
        writeln!(
            code,
            "const INPUT_NAMES: &[&str] = &{:?};
             const SHAPES: &[&[&str]] = &[{shapes}];
             const RANGES: &[Option<(i64, i64)>] = &{ranges:?};
             const ROOTS: &[usize] = &{:?};
             const PARAMETERS: &[usize] = &{indices:?};
             const PARAMETER_NAMES: &[&str] = &{names:?};
             const SELECTED: &[usize] = &{:?};
             const RECIPE: &str = {recipe:?};
             const INITIAL: Schema = {};
             const BATCH: Schema = {};
             const GRADIENT: Schema = {};",
            plan.input_names,
            self.group.roots,
            self.targets,
            schema(&self.group.layout),
            schema(&batch),
            schema(&self.layout),
        )
        .unwrap();
        for (operation, constant) in [
            ("input_group", "GROUP_SITE"),
            ("adamw", "ADAM_SITE"),
            ("adamw_restore", "RESTORE_SITE"),
        ] {
            let site = sites.site(operation, plan.signature.clone(), None);
            writeln!(code, "const {constant}: Site = {site};").unwrap();
        }
        artifact.include(
            "grouped_training_driver",
            &[include_str!("training_runtime.rs")],
        );
        artifact.rust.push_str(
            "\n}\nfn main() -> std::process::ExitCode { native_main(array_runtime::train) }\n",
        );
        artifact
    }

    pub(in crate::composite::arrays) fn emit_reverse(
        &self,
        code: &mut String,
        sites: &Sites<'_>,
        fast: bool,
    ) {
        let plan = self.group.plan;
        let loss = self.loss;
        let slots = (0..plan.slots.len())
            .map(|i| format!("&v{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let rules = plan.rules(loss);
        let mut active = vec![false; plan.slots.len()];
        for &target in &self.targets {
            active[target] = true;
        }
        for (i, &(src, _, rule)) in rules.iter().enumerate() {
            active[i + 1] |= rule.sources(src).into_iter().flatten().any(|id| active[id]);
        }
        writeln!(code, "let slots = [{slots}];\nlet mut adj = Adjoints::seed(&slots, {loss}, vec!{active:?}, {fast}, ROOTS);").unwrap();
        for (i, &(src, line, rule)) in rules.iter().enumerate().rev() {
            if !active[i + 1] || matches!(rule, Rule::Input) {
                continue;
            }
            let step = &plan.steps[i];
            let site = sites.site(step.operation(), step.origin.clone(), step.call.clone());
            let prefix = sites.line_prefix(line);
            let dst = i + 1;
            writeln!(code, "adj.pull_step(&slots, {src}, {dst}, Rule::{rule:?}, None).map_err(|failure| {{
                let error = TensorFailure::Backward {{ slot: {dst}, line: {line}, failure: Box::new(failure) }};
                tensor_failure(error, {site}, None).with_message_prefix({prefix:?})
            }})?;").unwrap();
        }
        let grad = sites.site("grad", plan.signature.clone(), None);
        let gradients = self
            .slots
            .iter()
            .map(|slot| {
                let i = slot.input;
                format!("adj.get({i}, &v{i}).map_err(|e| tensor_failure(e, {grad}, None))?")
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            code,
            "Ok((v{loss}.values().next().expect(\"scalar objective\"), vec![{gradients}]))"
        )
        .unwrap();
    }
}
