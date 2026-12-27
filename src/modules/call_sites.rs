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

const NOT_FOR_EVERY_TYPE: &str = "it does not work for every type: ";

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
    constant: bool,
    error: Option<String>,
}

/// What became of a helper that could not be checked alone.
pub struct Helper {
    pub target: Target,
    /// One-based line of its definition.
    pub line: usize,
    /// Whether it is a value such as `limit ← 100`.
    pub constant: bool,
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
        // An untyped constant has the type that its body gives it in a caller.
        // `total ← sum` takes one argument.
        let parameters = def.arguments().unwrap_or(1);
        if !def.signature.is_empty()
            || def.spec.is_some()
            || def.is_hole()
            || def.is_type_declaration()
            || def.name.text == "main"
        {
            return false;
        }
        let error = if parameters != 1 {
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
            constant: def.constant,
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

    pub fn is_checked(&self, target: &Target) -> bool {
        self.checked.contains(target)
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
            constant: helper.constant,
        })
    }
}

/// Why an uncalled helper was not checked, and how to have it checked.
pub fn unchecked(helper: &Helper) -> String {
    let name = helper.target.definition.as_deref().unwrap_or_default();
    if helper.constant {
        return format!(
            "{name} was not checked: no checked code uses it; add a type, as in '{name} : Int ← …', or a use"
        );
    }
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

/// The type that stands for `Type symbol` while a body is checked.
fn stand_in(caller: &str, symbol: &str) -> String {
    format!("C{}Type_{symbol}", &caller[1..])
}

/// Replace each `Type a`, and collect the names.
fn without_symbols(text: &str, caller: &str, symbols: &mut BTreeSet<String>) -> String {
    let scanned = crate::source::scan(text);
    let mut out = String::new();
    let mut at = 0;
    for pair in scanned.tokens.windows(2) {
        let symbol = &text[pair[1].span.clone()];
        if &text[pair[0].span.clone()] == "Type" && crate::source::identifier(symbol) {
            out.push_str(&text[at..pair[0].span.start]);
            out.push_str(&stand_in(caller, symbol));
            symbols.insert(symbol.into());
            at = pair[1].span.end;
        }
    }
    out + &text[at..]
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
    /// Each `Type a` becomes a new type, so the body cannot assume anything
    /// about it. A body that does, such as one that adds two of them, is left
    /// to its calls. Returns what was checked, or None if `def` takes no function.
    pub fn check_function_helper(
        &self,
        file: &Path,
        def: &Definition,
        calls: &mut CallSites,
    ) -> Result<Option<String>, String> {
        // The text before expansion, so that names resolve as they do in `def`.
        let expanded = self.with_expanded_signature(file, def)?;
        if !expanded.takes_function() || def.is_type_declaration() {
            return Ok(None);
        }
        self.check_with_stand_ins(file, def, calls)
    }

    /// Check the body of a helper with a signature that nothing calls. Returns
    /// what is wrong if a call could still give it types with which it works.
    pub fn check_uncalled(
        &self,
        file: &Path,
        def: &Definition,
        calls: &mut CallSites,
    ) -> Result<Option<String>, String> {
        if super::link::has_symbolic_signature(&self.with_expanded_signature(file, def)?) {
            let note = self.check_with_stand_ins(file, def, calls);
            let note = note.unwrap_or_else(Some).unwrap_or_default();
            let reason = note.split_once(NOT_FOR_EVERY_TYPE);
            return Ok(reason.map(|(_, why)| why.to_owned()));
        }
        // The scalar evaluator takes most of them as an entry, and its errors
        // are about the body. The others need an entry or a caller of their own.
        let target = target(file, def);
        let reachable = self.reachable(&target);
        let scalar = super::link::EntryAs::Scalar;
        let linked = self.lower_mode(target, reachable, false, false, scalar, None);
        let linked = linked.map_err(String::from);
        let error = match linked.and_then(|linked| Self::check_linked(&linked, calls)) {
            Ok(()) => return Ok(None),
            Err(error) => error,
        };
        if self.check_alone(file, def).is_ok()
            || self.check_with_stand_ins(file, def, calls).is_ok()
        {
            return Ok(None);
        }
        Err(error)
    }

    fn check_linked(linked: &Linked, calls: &mut CallSites) -> Result<(), String> {
        if let Some(plan) = linked.ordered_plan()? {
            calls.checked(linked, Checked::Ordered(&plan));
        } else {
            let program = linked
                .composite_program()
                .map_err(|e| linked.diagnostic(e))?;
            calls.checked(linked, Checked::Composite(&program));
        }
        Ok(())
    }

    fn check_with_stand_ins(
        &self,
        file: &Path,
        def: &Definition,
        calls: &mut CallSites,
    ) -> Result<Option<String>, String> {
        let expanded = self.with_expanded_signature(file, def)?;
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
                        "checked only where it is called, because its function type is from another module".into(),
                    ));
                }
            };
            parameters.push(format!("a{i}: {}", grouped(output)));
            let blanks = vec!["_"; inputs.len()].join(", ");
            arguments.push(format!("({blanks}) ↦ a{i}"));
        }
        let mut symbols = BTreeSet::new();
        let parameters = without_symbols(&parameters.join(", "), &name, &mut symbols);
        let result = without_symbols(&result, &name, &mut symbols);
        if !symbols.is_empty() {
            self.check_helper_signature(file, def)?;
        }
        let mut caller = String::from("\n");
        for symbol in &symbols {
            let stand_in = stand_in(&name, symbol);
            caller.push_str(&format!("type {stand_in} ← {stand_in}(Int)\n"));
        }
        caller.push_str(&format!(
            "{name}({parameters}) → {result} ← {}({})\n",
            def.name.text,
            arguments.join(", ")
        ));
        let project = self.with_appended(file, &caller)?;
        let target = Target {
            module: file.to_owned(),
            definition: Some(name.clone()),
        };
        let caller = project.definition(&target).expect("the added caller");
        let line = caller.name.line + 1;
        // The caller is not in the file, so an error there is about `def`.
        let clean = |error: String| {
            let error = symbols.iter().fold(error, |error, symbol| {
                let (stand_in, shown) = (stand_in(&name, symbol), format!("Type {symbol}"));
                // A nominal type is shown with its module.
                let module = file.file_name().unwrap_or_default().to_string_lossy();
                error
                    .replace(&format!("{stand_in}@{}", file.display()), &shown)
                    .replace(&format!("{stand_in}@{module}"), &shown)
                    .replace(&stand_in, &shown)
            });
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
        let mut check = || {
            let linked = project.link_definition(file, caller)?;
            Self::check_linked(&linked, calls)
        };
        match check().map_err(clean) {
            Ok(()) if symbols.is_empty() => {
                Ok(Some("type checked for any function it is given".into()))
            }
            Ok(()) => Ok(Some(
                "type checked for any types and function it is given".into(),
            )),
            Err(error) if symbols.is_empty() => Err(error),
            Err(error) => Ok(Some(format!(
                "checked only where it is called, because {NOT_FOR_EVERY_TYPE}{}",
                error.lines().next().unwrap_or_default()
            ))),
        }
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
