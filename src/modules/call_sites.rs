//! Checking helpers whose parameter types come from their calls.
//!
//! `twice(f, x) ← f(f(x))` has no type of its own. Checking a caller
//! specializes and checks its body, so a helper is accepted once checking some
//! definition expanded it. Being named is not enough: a helper passed to a
//! function that never applies it stays unchecked, and the report says so.

use super::{Definition, Linked, OrderedPlan, Project, Target};
use crate::{composite::scalars, products};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Helpers waiting for a checked caller, in source order.
#[derive(Default)]
pub struct CallSites {
    waiting: Vec<Waiting>,
    checked: BTreeSet<Target>,
}

/// A definition that passed checking, in the form its frontend produced.
pub enum Checked<'a, 'l> {
    Ordered(&'a OrderedPlan<'l>),
    Composite(&'a crate::composite::Program),
    Vector(&'a crate::Graph),
}

struct Waiting {
    target: Target,
    line: usize,
    error: Option<String>,
}

/// What became of a helper that could not be checked alone.
pub struct Helper {
    pub target: Target,
    /// One-based line of its definition.
    pub line: usize,
    pub outcome: Outcome,
}

pub enum Outcome {
    /// A checked definition calls it.
    Checked,
    /// Nothing checked calls it, and its parameter types are unknown.
    Unchecked,
    /// Nothing checked calls it, and it fails as an integer-vector function.
    Failed(String),
}

impl CallSites {
    /// Whether `def` must wait for its callers. A helper with one parameter
    /// waits only if it cannot be checked as an integer-vector function.
    pub fn defer(&mut self, project: &Project, file: &Path, def: &Definition) -> bool {
        let Some(parameters) = def.parameters.as_ref().filter(|p| !p.is_empty()) else {
            return false;
        };
        if !def.signature.is_empty()
            || def.spec.is_some()
            || def.is_hole()
            || def.is_type_declaration()
            || def.name.text == "main"
        {
            return false;
        }
        let error = if parameters.len() > 1 {
            None
        } else {
            match project.check_alone(file, def) {
                Ok(()) => return false,
                Err(error) => Some(error),
            }
        };
        self.waiting.push(Waiting {
            target: target(file, def),
            line: def.name.line + 1,
            error,
        });
        true
    }

    /// Record the helpers that checking `program` expanded.
    pub fn checked(&mut self, linked: &Linked, program: Checked<'_, '_>) {
        let names = match program {
            Checked::Ordered(plan) => &plan.expanded,
            Checked::Composite(program) => program.expanded(),
            Checked::Vector(graph) => &graph.expanded,
        };
        self.checked.extend(
            names
                .iter()
                .filter_map(|name| linked.definition_target(name).cloned()),
        );
    }

    pub fn finish(self) -> impl Iterator<Item = Helper> {
        let checked = self.checked;
        self.waiting.into_iter().map(move |helper| Helper {
            outcome: if checked.contains(&helper.target) {
                Outcome::Checked
            } else {
                helper.error.map_or(Outcome::Unchecked, Outcome::Failed)
            },
            target: helper.target,
            line: helper.line,
        })
    }
}

/// Why an uncalled helper was not checked, and how to have it checked.
pub fn unchecked(name: &str) -> String {
    format!(
        "{name} was not checked: no checked code calls it, so its parameter types are unknown; add a signature or a call"
    )
}

/// A parameter type that contains `→` or `×` needs parentheses.
fn grouped(ty: &str) -> String {
    if products::arrow(ty).is_some() || products::split(ty, '×').count() > 1 {
        format!("({ty})")
    } else {
        ty.into()
    }
}

fn target(file: &Path, def: &Definition) -> Target {
    Target {
        module: file.to_owned(),
        definition: Some(def.name.text.clone()),
    }
}

impl Project {
    /// Check the body of a function that takes functions, using only their
    /// declared types. Such a function has no plan of its own, because each
    /// call expands it. So add a caller that passes stand-ins, whose results
    /// are inputs of the caller: `applyTo(_ ↦ a0, a1)`.
    /// Returns what was checked, or None if `def` takes no function.
    pub fn check_function_helper(
        &self,
        file: &Path,
        def: &Definition,
        calls: &mut CallSites,
    ) -> Result<Option<&'static str>, String> {
        // The text before expansion, so that names resolve as they do in `def`.
        let expanded = self.with_expanded_signature(file, def)?;
        if !expanded.takes_function() || def.is_type_declaration() {
            return Ok(None);
        }
        let types = expanded.signature_parts().expect("a signature").0;
        let (input, result) = def.signature_parts().ok_or("missing signature")?;
        let split = |text| products::split(text, '×').map(str::to_owned).collect();
        let (types, written): (Vec<String>, Vec<String>) = (split(&types), split(&input));
        let mut name = String::from("checkedCaller");
        while self.files[file]
            .module
            .definitions
            .iter()
            .any(|d| d.name.text == name)
        {
            name.push('X');
        }
        let mut parameters = vec![];
        let mut arguments = vec![];
        for (i, (ty, written)) in types.iter().zip(&written).enumerate() {
            let Some((inputs, output)) = products::function_type(ty) else {
                parameters.push(format!("a{i}: {}", grouped(written)));
                arguments.push(format!("a{i}"));
                continue;
            };
            // Prefer the text in this file, whose names resolve here.
            let alias = self.files[file]
                .module
                .definitions
                .iter()
                .find(|d| d.name.text == written.trim_matches(['(', ')']).trim())
                .and_then(|d| d.type_alias.as_ref())
                .map(|part| part.text.as_str());
            let output = match products::function_type(written)
                .or_else(|| products::function_type(alias?))
            {
                Some((_, output)) => output,
                None if scalars::validate_type(output, &BTreeMap::new()).is_ok() => output,
                None => {
                    return Ok(Some(
                        "checked only where it is called, because its function type is from another module",
                    ));
                }
            };
            parameters.push(format!("a{i}: {}", grouped(output)));
            let blanks = vec!["_"; inputs.len()].join(", ");
            arguments.push(format!("({blanks}) ↦ a{i}"));
        }
        let caller = format!(
            "\n{name}({}) → {result} ← {}({})\n",
            parameters.join(", "),
            def.name.text,
            arguments.join(", ")
        );
        let project = self.with_appended(file, &caller)?;
        let target = Target {
            module: file.to_owned(),
            definition: Some(name),
        };
        let caller = project.definition(&target).expect("the added caller");
        let line = caller.name.line + 1;
        // The caller is not in the file, so an error there is about `def`.
        let clean = |error: String| {
            error
                .lines()
                .filter(|l| !(l.contains("called from ") && l.ends_with(&format!(":line {line}"))))
                .collect::<Vec<_>>()
                .join("\n")
                .replace(
                    &format!(":line {line}:"),
                    &format!(":line {}:", def.name.line + 1),
                )
        };
        let linked = project.link_definition(file, caller).map_err(clean)?;
        if let Some(plan) = linked.ordered_plan().map_err(clean)? {
            calls.checked(&linked, Checked::Ordered(&plan));
        } else {
            let program = linked
                .composite_program()
                .map_err(|e| clean(linked.diagnostic(e)))?;
            calls.checked(&linked, Checked::Composite(&program));
        }
        Ok(Some("type checked for any function it is given"))
    }

    fn check_alone(&self, file: &Path, def: &Definition) -> Result<(), String> {
        let linked = self.link_definition(file, def)?;
        if linked.ordered_plan()?.is_some() {
            return Ok(());
        }
        if linked.requires_linked_scalars()
            || !crate::report_header(&linked.source)
                && crate::composite::Program::uses_extensions(&linked.source)
        {
            linked
                .composite_program()
                .map_err(|e| linked.diagnostic(e))?;
        } else {
            crate::parse(&linked.source).map_err(|e| linked.diagnostic(e))?;
        }
        Ok(())
    }
}
