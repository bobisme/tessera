//! Entries that `run --text` and `test --examples` call with values from outside.
use super::{EffectBindings, Linked, OrderedPlan, Project, Target, link::EntryAs};
use crate::{
    ExecutionFailure, ExecutionLimits,
    composite::{evaluator::Evaluator, scalars::examples::Mismatch},
};
use serde_json::Value;

const TEXT: &str =
    "--text needs an entry with one String parameter that returns String or Result String e";

impl Linked {
    fn called_name(&self) -> &str {
        self.entry_name.as_deref().unwrap_or("the entry")
    }

    /// The plan of an entry for `run --text`, or why it cannot take text.
    pub fn text_plan(&self) -> Result<OrderedPlan<'_>, ExecutionFailure> {
        let refuse = |found: String| {
            let name = self.called_name();
            let message = self.diagnostic(format!("{TEXT}; {name} {found}"));
            ExecutionFailure::unsupported_target("run", "--text", message)
        };
        if self.evaluator != Evaluator::Scalar {
            return Err(refuse(match crate::types::signature(&self.source) {
                Some((_, _, signature)) => format!("has the type {signature}"),
                None => "states no types".into(),
            }));
        }
        let plan = self.scalar_plan()?;
        if plan.scalar_plan().takes_and_gives_text() {
            Ok(plan)
        } else {
            let found = format!("has the type {}", plan.scalar_plan().entry_type());
            Err(refuse(found))
        }
    }
}

impl OrderedPlan<'_> {
    /// Run a plan from [`Linked::text_plan`] on `text`, and return the text of its
    /// result. A returned `Err` is a failure.
    pub fn run_text(
        &self,
        text: &str,
        bindings: &mut EffectBindings<'_>,
        limits: ExecutionLimits,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        if limits.enabled() {
            self.check_execution_limits(limits)?;
        }
        self.with_bindings(bindings, |bindings| {
            self.scalar_plan().run_text(text, Some(bindings), limits)
        })
    }

    /// Why no example can call this entry.
    pub(crate) fn example_refusal(&self) -> Option<String> {
        let name = self.linked().called_name();
        let kind = self.scalar_plan().unreadable()?;
        Some(self.linked().diagnostic(format!(
            "an example cannot give a {kind} as JSON, and {name} has the type {}; choose another function with --only NAME",
            self.scalar_plan().entry_type()
        )))
    }

    pub(crate) fn run_example(
        &self,
        args: &[Value],
        output: &Value,
        bindings: &mut EffectBindings<'_>,
    ) -> Result<(Option<Mismatch>, Vec<String>), ExecutionFailure> {
        self.with_bindings(bindings, |bindings| {
            self.scalar_plan().run_example(args, output, Some(bindings))
        })
    }
}

impl Project {
    /// Link an entry for the evaluator that takes values of every type, also if
    /// its signature selects an evaluator for arrays.
    pub fn link_called_entry(
        &self,
        only: Option<&str>,
        package_path: bool,
    ) -> Result<Linked, ExecutionFailure> {
        let linked = self.link_entry_with_failure(only, package_path)?;
        if linked.evaluator == Evaluator::Scalar {
            return Ok(linked);
        }
        let entry = &self.workspace.entry;
        let main = self
            .entry_definition(only)
            .ok_or("missing entry definition")?;
        let name = &main.name.text;
        if main.signature.is_empty() {
            return Err(format!(
                "{}: --examples needs the types of the parameters and the result of {name}",
                entry.display()
            )
            .into());
        }
        let target = Target {
            module: entry.clone(),
            definition: Some(name.clone()),
        };
        let reachable = self.reachable(&target);
        // Missing: calling a function that only arrays run (bn-281ph).
        self.lower_mode(target, reachable, false, false, EntryAs::Scalar, None)
            .map_err(|refusal| ExecutionFailure::from(refusal).to_string())
            .and_then(|linked| {
                linked.scalar_plan()?;
                Ok(linked)
            })
            .map_err(|why| {
                let message = format!(
                    "--examples cannot call {name}, because only the evaluator for arrays runs it: {why}"
                );
                ExecutionFailure::unsupported_target("test", "--examples", message)
            })
    }
}
