//! The only place that knows how Tessera is written. A change of the notation
//! changes this file and no other.
use super::program::*;
use std::fmt::Write;

const IMPORTS: &str = "use std.bits as bits\nuse std.collections as dict\nuse std.seq as seq\nuse std.text as text\n\n";

/// The text of a program, and for each of its lines the function in it.
pub fn print(program: &Program) -> (String, Vec<Option<String>>) {
    let mut out = String::new();
    if program
        .helpers
        .iter()
        .chain(&program.tests)
        .any(Function::has_tasks)
    {
        // Only this makes it a program with effects.
        out += "use std.task as task\n";
    }
    out += IMPORTS;
    let cases = cases()
        .into_iter()
        .map(|(name, holds)| match holds.as_slice() {
            [] => name.to_owned(),
            holds => format!("{name}({})", list(holds, ty)),
        });
    writeln!(
        out,
        "type Shape ← {}\n",
        cases.collect::<Vec<_>>().join(" | ")
    )
    .unwrap();
    let mut lines = vec![None; out.lines().count()];
    for function in program.helpers.iter().chain(&program.tests) {
        let text = self::function(function);
        lines.extend(text.lines().map(|_| Some(function.name.clone())));
        out += &text;
    }
    let pool = list(&program.pool, |(name, kind)| {
        format!("{name}: {}", ty(kind))
    });
    let comma = if pool.is_empty() { "" } else { ", " };
    writeln!(out, "main(which: Int{comma}{pool}) → String ← match which").unwrap();
    for (at, test) in program.tests.iter().enumerate() {
        let given = list(&test.params, |(name, _)| name.clone());
        writeln!(out, "  {at} → f\"{{{}({given})}}\"", test.name).unwrap();
    }
    out += "  _ → \"\"\n";
    (out, lines)
}

fn list<T>(items: &[T], one: impl Fn(&T) -> String) -> String {
    items.iter().map(one).collect::<Vec<_>>().join(", ")
}

fn len(len: &Len) -> String {
    match len {
        Len::Fixed(n) => n.to_string(),
        Len::Named(name) => (*name).into(),
        Len::Any => "_".into(),
    }
}

pub fn ty(kind: &Ty) -> String {
    // An argument of another type.
    let inner = |kind: &Ty| match kind {
        Ty::Int
        | Ty::F64
        | Ty::Bool
        | Ty::Text
        | Ty::Shape
        | Ty::Unit
        | Ty::Tuple(_)
        | Ty::Record(_) => ty(kind),
        _ => format!("({})", ty(kind)),
    };
    match kind {
        Ty::Int => "Int".into(),
        Ty::F64 => "F64".into(),
        Ty::Bool => "Bool".into(),
        Ty::Text => "String".into(),
        Ty::Shape => "Shape".into(),
        Ty::Param(name) => format!("Type {name}"),
        Ty::Unit => "Unit".into(),
        Ty::Ticket(_) => unreachable!("no program states it"),
        Ty::Seq(item) => format!("Seq {}", inner(item)),
        Ty::Vec(item, n) => format!("Vec {} {}", inner(item), len(n)),
        Ty::Grid(item, m, n) => format!("Matrix {} {} {}", inner(item), len(m), len(n)),
        Ty::Option(item) => format!("Option {}", inner(item)),
        Ty::Result(ok, error) => format!("Result {} {}", inner(ok), inner(error)),
        Ty::Map(key, value) => format!("Map {} {}", inner(key), inner(value)),
        Ty::Tuple(items) => format!("({})", list(items, ty)),
        Ty::Record(fields) => {
            let fields = fields
                .iter()
                .map(|(name, kind)| format!("{name}: {}", ty(kind)));
            format!("⟨{}⟩", fields.collect::<Vec<_>>().join(" ∥ "))
        }
    }
}

fn function(function: &Function) -> String {
    let params = list(&function.params, |(name, kind)| {
        format!("{name}: {}", ty(kind))
    });
    let mut out = format!("{}({params}) → {}", function.name, ty(&function.result));
    if let Some(most) = function.shorter {
        let first = &function.params[0].0;
        write!(out, "\n  spec\n    requires length({first}) ≤ {most}\n ").unwrap();
    }
    out += " ←";
    block(&function.body, 1, &mut out);
    out + "\n"
}

/// A block on the lines below, or one expression on this line.
fn block(block: &Block, depth: usize, out: &mut String) {
    if block.lets.is_empty() {
        return body(&block.value, depth, out);
    }
    for line in &block.lets {
        write!(out, "\n{}{}", "  ".repeat(depth), line.name).unwrap();
        if let Some(kind) = &line.ty {
            write!(out, ": {}", ty(kind)).unwrap();
        }
        *out += " ←";
        body(&line.value, depth + 1, out);
    }
    write!(out, "\n{}", "  ".repeat(depth)).unwrap();
    let mut last = String::new();
    body(&block.value, depth + 1, &mut last);
    *out += last.trim_start();
}

fn body(body: &Body, depth: usize, out: &mut String) {
    match body {
        Body::Plain(value) => write!(out, " {}", expr(value)).unwrap(),
        Body::Match(subject, arms) => {
            write!(out, " match {}", expr(subject)).unwrap();
            for (pattern, arm) in arms {
                write!(out, "\n{}{} →", "  ".repeat(depth), self::pattern(pattern)).unwrap();
                block(arm, depth + 1, out);
            }
        }
    }
}

fn pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Some(name) => format!("Some({name})"),
        Pattern::None => "None".into(),
        Pattern::Ok(name) => format!("Ok({name})"),
        Pattern::Err(name) => format!("Err({name})"),
        Pattern::Empty => "[]".into(),
        Pattern::First(first, rest) => format!("[{first}, ..{rest}]"),
        Pattern::Exactly(names) => format!("[{}]", names.join(", ")),
        Pattern::Case(name, vars) if vars.is_empty() => (*name).into(),
        Pattern::Case(name, vars) => format!("{name}({})", vars.join(", ")),
        Pattern::Any => "_".into(),
    }
}

fn text(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out += "\\n",
            _ => out.push(c),
        }
    }
    out + "\""
}

pub fn expr(value: &Expr) -> String {
    let part = |at: usize| expr(&value.parts[at]);
    let all = || list(&value.parts, expr);
    let infix = |sign: &str| format!("({} {sign} {})", part(0), part(1));
    let call = |name: &str| format!("{name}({})", all());
    // The function first, as today.
    let step = |name: &str| {
        let vars = match value.vars.as_slice() {
            [one] => one.clone(),
            more => format!("({})", more.join(", ")),
        };
        let inner = value.parts.last().map(expr).unwrap_or_default();
        match value.parts.len() {
            2 => format!("{name}({vars} ↦ {inner}, {})", part(0)),
            _ => format!("{name}({vars} ↦ {inner}, {}, {})", part(1), part(0)),
        }
    };
    match &value.op {
        Op::Name(name) => name.clone(),
        Op::Int(n) if *n < 0 => format!("({n})"),
        Op::Int(n) => n.to_string(),
        Op::Float(x) if x.is_sign_negative() => format!("({x:?})"),
        Op::Float(x) => format!("{x:?}"),
        Op::Flag(flag) => flag.to_string(),
        Op::Text(value) => text(value),
        Op::Add => infix("+"),
        Op::Sub => infix("-"),
        Op::Mul => infix("×"),
        Op::Div => infix("÷"),
        Op::Quotient => call("quotient"),
        Op::BitAnd => call("bits.bitAnd"),
        Op::BitOr => call("bits.bitOr"),
        Op::BitXor => call("bits.bitXor"),
        Op::CountOnes => call("bits.countOnes"),
        Op::Equal => infix("="),
        Op::Unequal => infix("≠"),
        Op::Less => infix("<"),
        Op::AtMost => infix("≤"),
        Op::And => infix("and"),
        Op::Or => infix("or"),
        Op::Not => call("not"),
        Op::Length => call("length"),
        Op::Sum => call("sum"),
        Op::Product => call("product"),
        Op::Index => format!("{}[{}]", part(0), part(1)),
        Op::Slice => format!("slice({}, {}, {})", part(1), part(2), part(0)),
        Op::EachEqual => call("equalEach"),
        Op::Keep => format!("filter({}, {})", part(1), part(0)),
        Op::Stack => call("stack"),
        Op::SortBy => step("sortBy"),
        Op::Upper => call("text.upper"),
        Op::Trim => call("text.trim"),
        Op::Words => call("text.words"),
        Op::Reverse => call("reverse"),
        Op::Sort => call("sort"),
        Op::Distinct => call("distinct"),
        Op::Append => call("seq.append"),
        Op::ToFloat => call("toF64"),
        Op::Show => {
            let parts = value.parts.iter().map(|part| format!("{{{}}}", expr(part)));
            format!("f\"{}\"", parts.collect::<Vec<_>>().join("-"))
        }
        Op::Items(spread) => {
            let items = value.parts.iter().zip(spread);
            let items = items
                .map(|(part, whole)| format!("{}{}", if *whole { ".." } else { "" }, expr(part)));
            format!("[{}]", items.collect::<Vec<_>>().join(", "))
        }
        Op::Dict => format!("dict.mapFromEntries([{}])", all()),
        Op::Insert => format!("dict.mapInsert({}, {}, {})", part(1), part(2), part(0)),
        Op::Lookup => format!("dict.mapGet({}, {})", part(1), part(0)),
        Op::Find => format!("dict.mapLookup({}, {})", part(1), part(0)),
        Op::Entries => call("dict.mapEntries"),
        Op::Some => call("Some"),
        Op::None => "None()".into(),
        Op::Ok => call("Ok"),
        Op::Err => call("Err"),
        Op::OrElse => call("getOr"),
        Op::Must => call("must"),
        Op::Tuple => format!("({})", all()),
        Op::Part(at) => format!("{}.{at}", part(0)),
        Op::Record => {
            let Ty::Record(fields) = &value.ty else {
                unreachable!("a record has a record type");
            };
            let fields = fields.iter().zip(&value.parts);
            let fields = fields.map(|((name, _), part)| format!("{name}: {}", expr(part)));
            format!("⟨{}⟩", fields.collect::<Vec<_>>().join(" ∥ "))
        }
        Op::Field(name) => format!("{}.{name}", part(0)),
        Op::Update(name) => format!("⟨{} ∥ {name}: {}⟩", part(0), part(1)),
        Op::Case(name) => call(name),
        Op::If => format!("(if {} then {} else {})", part(0), part(1), part(2)),
        Op::Map => step("map"),
        Op::Filter => step("filter"),
        Op::Fold => step("fold"),
        Op::Scan => step("scan"),
        Op::TryFold => step("tryFold"),
        Op::Shrinking => {
            let [state, number] = value.vars.as_slice() else {
                unreachable!("two names")
            };
            let [start, from, size, done, result, next, less] = [0, 1, 2, 3, 4, 5, 6].map(part);
            format!(
                "loopDecreasing(({start}, {from}), (({state}, {number})) ↦ {size}, (({state}, {number})) ↦ if {done} then Stop({result}) else Continue(({next}, {less})))"
            )
        }
        Op::Call(name) => call(name),
        Op::Both => format!("task.both(unit ↦ {}, unit ↦ {}, [])", part(0), part(1)),
        Op::MapTasks(most) => {
            let (item, body) = (&value.vars[0], part(1));
            format!(
                "task.mapConcurrent({most}, {item} ↦ {body}, {}, [])",
                part(0)
            )
        }
        Op::Scope => format!("task.scope({})", part(0)),
        Op::Spawn => format!("task.spawn(unit ↦ {}, [])", part(0)),
        Op::Join => call("task.join"),
        Op::Cancel => call("task.cancel"),
        Op::Yield => "task.yield()".into(),
        Op::MatrixProduct => infix("@"),
        Op::Transpose(true) => call("transpose"),
        Op::Transpose(false) => format!("({} → transpose)", part(0)),
        Op::SwapAxes => format!("({} → swapAxes 0 1)", part(0)),
        Op::Einsum(from, to) => format!("einsum[{from}→{to}]({})", all()),
        Op::Softmax(axis) => format!("({} → softmax {axis})", part(0)),
        Op::LayerNorm(axis) => format!("({} → layerNorm {axis})", part(0)),
        Op::Flatten => format!("({} → flatten)", part(0)),
        Op::Compact => format!("({} → compact)", part(0)),
        Op::Reshape(lengths, brackets) => {
            let shown = |length: &Option<usize>| length.map_or("_".into(), |n| n.to_string());
            let lengths = lengths.iter().map(shown).collect::<Vec<_>>().join(", ");
            let shape = if *brackets {
                format!("([{lengths}])")
            } else {
                format!(" [{lengths}]")
            };
            format!("({} → reshape{shape})", part(0))
        }
        Op::SliceAxis([axis, start, end], true) => {
            format!("({} → sliceAxis({axis}, {start}, {end}))", part(0))
        }
        Op::SliceAxis([axis, start, end], false) => {
            format!("({} → sliceAxis {axis} {start} {end})", part(0))
        }
        Op::Exp => call("exp"),
        Op::Root => call("sqrt"),
        Op::SumAxis(axis) => format!("({} → sumAxis {axis})", part(0)),
    }
}
