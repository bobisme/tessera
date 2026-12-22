//! Checking helpers whose parameter types come from their calls.
//!
//! `twice(f, x) ← f(f(x))` has no type of its own. Checking a caller
//! specializes and checks its body, so a helper is accepted once checking some
//! definition expanded it. Being named is not enough: a helper passed to a
//! function that never applies it stays unchecked, and the report says so.

use super::{Definition, Linked, OrderedPlan, Project, Target};
use std::{collections::BTreeSet, path::Path};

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

fn target(file: &Path, def: &Definition) -> Target {
    Target {
        module: file.to_owned(),
        definition: Some(def.name.text.clone()),
    }
}

impl Project {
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
