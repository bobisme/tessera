//! Make a program that shows a difference smaller, as long as it still does. A
//! change may make a program that is refused: then it shows nothing and is left.
use super::{
    compare::{Difference, Tools},
    program::*,
};

pub fn smaller(tools: &Tools, mut found: Difference, mut attempts: usize) -> Difference {
    loop {
        let mut better = None;
        for (program, input) in changes(&found) {
            if attempts == 0 {
                return found;
            }
            attempts -= 1;
            better = tools.still(&found, program, input);
            if better.is_some() {
                break;
            }
        }
        match better {
            Some(next) => found = next,
            None => return found,
        }
    }
}

/// Programs and inputs that are one step smaller, large steps first.
fn changes(found: &Difference) -> Vec<(Program, Vec<Datum>)> {
    let test = &found.program.tests[0];
    let mut programs = vec![];
    let mut tests = functions(test);
    // A part of the result instead of all of it.
    if let Body::Plain(value) = &*test.body.value {
        for part in &value.parts {
            let body = Block {
                lets: test.body.lets.clone(),
                value: Body::Plain(part.clone()).into(),
            };
            tests.insert(
                0,
                Function {
                    result: part.ty.clone(),
                    body,
                    ..test.clone()
                },
            );
        }
    }
    for test in tests {
        programs.push(found.program.only(vec![test]));
    }
    for (at, helper) in found.program.helpers.iter().enumerate() {
        for helper in functions(helper) {
            let mut program = found.program.clone();
            program.helpers[at] = helper;
            programs.push(program.only(program.tests.clone()));
        }
    }
    let mut out = vec![];
    for program in programs {
        // The arguments that are left.
        let given = found.program.pool.iter().zip(&found.input);
        let given =
            given.filter(|((name, _), _)| program.pool.iter().any(|(other, _)| other == name));
        out.push((
            program.clone(),
            given.map(|(_, value)| value.clone()).collect(),
        ));
    }
    for (at, value) in found.input.iter().enumerate() {
        for value in simpler(value) {
            let mut input = found.input.clone();
            input[at] = value;
            out.push((found.program.clone(), input));
        }
    }
    out
}

fn functions(function: &Function) -> Vec<Function> {
    let mut out = vec![];
    for at in 0..function.params.len() {
        let unused = !function.names(&function.params[at].0);
        // Only `main` calls a function under test, with what it asks for.
        let tested = function.name.starts_with('f') || function.name.starts_with("direct");
        if unused && tested {
            let mut less = function.clone();
            less.params.remove(at);
            out.push(less);
        }
    }
    for at in 0..function.body.lets.len() {
        let mut less = function.clone();
        let line = less.body.lets.remove(at);
        if !less.names(&line.name) {
            out.push(less);
        }
    }
    let mut arms = vec![];
    flat(&function.body, &mut |block| arms.push(block));
    out.extend(arms.into_iter().map(|body| Function {
        body,
        ..function.clone()
    }));
    let mut count = 0;
    function.body.visit(&mut |_| count += 1);
    for at in 0..count {
        let mut options = vec![];
        change(&function.body, at, &mut |old| {
            options = instead(old, function);
            old.clone()
        });
        for new in options {
            let body = change(&function.body, at, &mut |_| new.clone());
            out.push(Function {
                body,
                ..function.clone()
            });
        }
    }
    out
}

/// A `match` replaced by one of its arms.
fn flat(block: &Block, give: &mut impl FnMut(Block)) {
    for (at, line) in block.lets.iter().enumerate() {
        if let Body::Match(_, arms) = &line.value {
            for (_, arm) in arms.iter().filter(|(_, arm)| arm.lets.is_empty()) {
                let mut less = block.clone();
                less.lets[at].value = (*arm.value).clone();
                give(less);
            }
        }
    }
    if let Body::Match(_, arms) = &*block.value {
        for (_, arm) in arms {
            let lets = block.lets.iter().chain(&arm.lets).cloned().collect();
            give(Block {
                lets,
                value: arm.value.clone(),
            });
        }
    }
}

/// The block with its expression number `at` replaced.
fn change(block: &Block, at: usize, new: &mut dyn FnMut(&Expr) -> Expr) -> Block {
    fn in_expr(e: &Expr, left: &mut usize, new: &mut dyn FnMut(&Expr) -> Expr) -> Expr {
        if *left == 0 {
            *left = usize::MAX;
            return new(e);
        }
        *left -= 1;
        let parts = e
            .parts
            .iter()
            .map(|part| in_expr(part, left, new))
            .collect();
        Expr { parts, ..e.clone() }
    }
    fn in_body(body: &Body, left: &mut usize, new: &mut dyn FnMut(&Expr) -> Expr) -> Body {
        match body {
            Body::Plain(e) => Body::Plain(in_expr(e, left, new)),
            Body::Match(e, arms) => {
                let e = in_expr(e, left, new);
                let arms = arms
                    .iter()
                    .map(|(pattern, arm)| (pattern.clone(), in_block(arm, left, new)));
                Body::Match(e, arms.collect())
            }
        }
    }
    fn in_block(block: &Block, left: &mut usize, new: &mut dyn FnMut(&Expr) -> Expr) -> Block {
        let lets = block
            .lets
            .iter()
            .map(|line| Let {
                value: in_body(&line.value, left, new),
                ..line.clone()
            })
            .collect();
        Block {
            lets,
            value: in_body(&block.value, left, new).into(),
        }
    }
    in_block(block, &mut { at }, new)
}

/// What can stand in the place of an expression.
fn instead(old: &Expr, function: &Function) -> Vec<Expr> {
    if old.parts.is_empty() && !matches!(old.op, Op::Text(_) | Op::Name(_) | Op::Int(_)) {
        return vec![];
    }
    let mut out = vec![];
    for part in &old.parts {
        let alike = match (&part.ty, &old.ty) {
            (a, b) if a == b => true,
            // Lengths may differ: the compiler decides.
            (a, b) => a.is_array() && b.is_array() && a.item() == b.item(),
        };
        if alike {
            out.push(part.clone());
        }
    }
    if !matches!(old.op, Op::Name(_)) {
        let same = function.params.iter().filter(|(_, ty)| *ty == old.ty);
        out.extend(same.map(|(name, ty)| Expr::name(name, ty.clone())));
    }
    out.extend(simplest(&old.ty).filter(|new| new != old));
    if let Op::Items(whole) = &old.op {
        for at in 0..whole.len() {
            let (mut whole, mut less) = (whole.clone(), old.clone());
            whole.remove(at);
            less.parts.remove(at);
            less.op = Op::Items(whole);
            out.push(less);
        }
    }
    out
}

fn simplest(ty: &Ty) -> Option<Expr> {
    let new = |op, parts| Some(Expr::new(ty.clone(), op, parts));
    match ty {
        Ty::Int => new(Op::Int(0), vec![]),
        Ty::F64 => new(Op::Float(0.0), vec![]),
        Ty::Bool => new(Op::Flag(true), vec![]),
        Ty::Text => new(Op::Text(String::new()), vec![]),
        Ty::Vec(item, Len::Fixed(n)) => new(Op::Items(vec![false; *n]), vec![simplest(item)?; *n]),
        Ty::Vec(item, Len::Any) | Ty::Seq(item) => {
            new(Op::Items(vec![false]), vec![simplest(item)?])
        }
        Ty::Option(_) => new(Op::None, vec![]),
        Ty::Result(ok, _) => new(Op::Ok, vec![simplest(ok)?]),
        Ty::Shape => new(Op::Case("Dot"), vec![]),
        _ => None,
    }
}

fn simpler(value: &Datum) -> Vec<Datum> {
    match value {
        Datum::Int(n) => [0, 1, n / 2]
            .into_iter()
            .filter(|m| m.unsigned_abs() < n.unsigned_abs())
            .map(Datum::Int)
            .collect(),
        Datum::Float(x) => [0.0f64, 1.0]
            .into_iter()
            .filter(|y| y.abs() < x.abs())
            .map(Datum::Float)
            .collect(),
        Datum::Flag(true) => vec![Datum::Flag(false)],
        Datum::Text(text) => ["", "a"]
            .into_iter()
            .filter(|new| new.len() < text.len())
            .map(|new| Datum::Text(new.into()))
            .collect(),
        Datum::List(items) => {
            let mut out = vec![];
            for at in 0..items.len() {
                let mut less = items.clone();
                less.remove(at);
                out.push(Datum::List(less));
            }
            out.extend(each(items).into_iter().map(Datum::List));
            out
        }
        Datum::Pair(items) => each(items).into_iter().map(Datum::Pair).collect(),
        Datum::Record(fields) => {
            let values: Vec<_> = fields.iter().map(|(_, value)| value.clone()).collect();
            let names = || fields.iter().map(|(name, _)| *name);
            each(&values)
                .into_iter()
                .map(|values| Datum::Record(names().zip(values).collect()))
                .collect()
        }
        Datum::Option(Some(value)) => {
            let less = simpler(value)
                .into_iter()
                .map(|value| Datum::Option(Some(value.into())));
            [Datum::Option(None)].into_iter().chain(less).collect()
        }
        Datum::Flag(false) | Datum::Option(None) => vec![],
    }
}

/// The items with one of them simpler.
fn each(items: &[Datum]) -> Vec<Vec<Datum>> {
    let mut out = vec![];
    for (at, item) in items.iter().enumerate() {
        for item in simpler(item) {
            let mut less = items.to_vec();
            less[at] = item;
            out.push(less);
        }
    }
    out
}
