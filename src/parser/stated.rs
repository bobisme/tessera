//! Types that a body states, attached to the values they are about.
//! See `composite::scalars::local_types`.
use super::{Callee, Operand, Parser, ScalarOp, SourceSpan};
use crate::{
    composite::scalars::local_types::{Stated, concrete},
    modules::local_types::{LinkedType, Role, subject},
    products::function_type,
};
use std::collections::{BTreeMap, BTreeSet};

/// A function type stated for a lambda. What it says about one call of the
/// lambda is checked at that call.
#[derive(Clone)]
pub(super) struct StatedFunction {
    name: String,
    line: usize,
    arguments: Vec<String>,
    result: String,
}

/// Lambdas with a type on every parameter, by their code. A body that nothing
/// calls has no steps, so its types would not be checked. `Plan::parse_once`
/// then lowers the program again to call each once, and drops the result.
#[derive(Default)]
pub(super) struct Typed {
    found: BTreeSet<usize>,
    pub called: BTreeSet<usize>,
    /// Those to call where they are written.
    pub probed: BTreeSet<usize>,
    /// The steps that stand for an argument, with its type.
    pub given: BTreeMap<usize, String>,
}

impl Typed {
    pub fn uncalled(&self) -> BTreeSet<usize> {
        self.found.difference(&self.called).copied().collect()
    }
}

impl Parser<'_> {
    /// Note a lambda or local function that states all its types.
    pub(super) fn note_typed(&mut self, index: usize) -> Result<(), String> {
        let linked = self.linked_types.filter(|_| self.scalars.is_some());
        let Some(linked) = linked.filter(|linked| !linked.local_types.is_empty()) else {
            return Ok(());
        };
        let at = |site: &SourceSpan, role| {
            let stated = linked.local_types.get(&(site.line, site.start));
            stated.filter(|stated| stated.role == role)
        };
        let code = self.lambdas[index].code;
        let parameters = self.lambda_code[&code].parameters.iter();
        let types: Option<Vec<_>> = parameters
            .map(|(_, site, _)| at(site, Role::Parameter).map(|stated| stated.ty.clone()))
            .collect();
        let result = at(&self.token_span(code), Role::Result).is_some();
        match types {
            Some(types) if result || !types.is_empty() => self.call_typed(index, types),
            _ => Ok(()),
        }
    }

    fn call_typed(&mut self, index: usize, types: Vec<String>) -> Result<(), String> {
        let code = self.lambdas[index].code;
        let names = self.linked_types.map(|linked| &linked.names);
        if !names.is_some_and(|names| types.iter().all(|ty| concrete(ty, names))) {
            return Ok(());
        }
        self.typed.found.insert(code);
        if !self.typed.probed.contains(&code) {
            return Ok(());
        }
        let site = self.token_span(code);
        let effects = self.scalar_effects;
        let mut arguments = vec![];
        for ty in types {
            let text = ScalarOp::text_literal("\"\"")?;
            let text = self.scalar(Operand::Slot(0), text, site.clone())?;
            let value = self.scalar(text, ScalarOp::Ascribe(ty.clone(), None), site.clone())?;
            self.typed.given.insert(self.graph.nodes.len() - 1, ty);
            arguments.push((value, site.clone()));
        }
        self.invoke_lambda(index, arguments, site)?;
        self.scalar_effects = effects;
        Ok(())
    }

    /// Note the type stated at `site` for `value`, if there is one.
    pub(super) fn state(
        &mut self,
        site: &SourceSpan,
        role: Role,
        value: Operand,
    ) -> Result<Operand, String> {
        let types = self.linked_types.map(|linked| &linked.local_types);
        match types.and_then(|types| types.get(&(site.line, site.start))) {
            Some(stated) if stated.role == role => self.state_as(stated.clone(), site.line, value),
            _ => Ok(value),
        }
    }

    fn state_as(
        &mut self,
        stated: LinkedType,
        line: usize,
        value: Operand,
    ) -> Result<Operand, String> {
        let LinkedType {
            name,
            role,
            ty,
            written,
        } = stated;
        let subject = subject(role, &name);
        match value {
            Operand::Slot(_) | Operand::Product(_) => {
                let calls = match role {
                    Role::Value => vec![],
                    Role::Parameter | Role::Result => self.call_lines(),
                };
                let layout = self.call_layout(value)?;
                self.stated.push(Stated {
                    name,
                    role,
                    ty,
                    written,
                    line,
                    calls,
                    layout,
                });
                Ok(value)
            }
            Operand::Function(function) => {
                let application = self.functions[function].clone();
                let arity = self.callee_arity(application.callee) - application.actuals.len();
                let Some((arguments, result)) = function_type(&ty) else {
                    return Err(format!(
                        "line {line}: {subject} is declared {ty}, but it is a function"
                    ));
                };
                if arguments.len() != arity {
                    return Err(format!(
                        "line {line}: {subject} is declared {ty}, but it takes {arity} argument{}",
                        if arity == 1 { "" } else { "s" }
                    ));
                }
                // bn-6zd7p
                let Callee::Lambda(index) = application.callee else {
                    return Err(format!(
                        "line {line}: {subject} can have a function type only if it is a lambda, as in x ↦ f(x); or leave the type out"
                    ));
                };
                if !application.actuals.is_empty() {
                    return Err(format!(
                        "line {line}: the type of {subject} cannot be checked; leave it out"
                    ));
                }
                let types = arguments.iter().map(|ty| ty.to_string()).collect();
                let mut lambda = self.lambdas[index].clone();
                lambda.stated.push(StatedFunction {
                    name,
                    line,
                    arguments: arguments.into_iter().map(str::to_owned).collect(),
                    result: result.to_owned(),
                });
                self.lambdas.push(lambda);
                let index = self.lambdas.len() - 1;
                self.call_typed(index, types)?;
                Ok(self.function(Callee::Lambda(index), vec![], application.site))
            }
            _ => Err(format!(
                "line {line}: the type of {subject} cannot be checked; leave it out"
            )),
        }
    }

    /// Note what the type of a lambda says about one of its arguments.
    pub(super) fn state_argument(
        &mut self,
        types: &[StatedFunction],
        position: usize,
        declaration: &SourceSpan,
        mut value: Operand,
    ) -> Result<Operand, String> {
        for function in types {
            let stated = LinkedType {
                name: format!("argument {} of '{}'", position + 1, function.name),
                role: Role::Parameter,
                ty: function.arguments[position].clone(),
                written: function.arguments[position].clone(),
            };
            value = self.state_as(stated, declaration.line, value)?;
        }
        Ok(value)
    }

    pub(super) fn state_result(
        &mut self,
        types: &[StatedFunction],
        mut value: Operand,
    ) -> Result<Operand, String> {
        for function in types {
            let stated = LinkedType {
                name: function.name.clone(),
                role: Role::Result,
                ty: function.result.clone(),
                written: function.result.clone(),
            };
            value = self.state_as(stated, function.line, value)?;
        }
        Ok(value)
    }
}
