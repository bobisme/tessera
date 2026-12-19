//! Emit a reduction loop for each sum, inlining the vector expressions it needs.
include!(env!("TESSERA_LIB"));
mod programs;
use programs::*;

fn expression(g: &Graph, id: usize, bounded: bool) -> String {
    let node = &g.nodes[id - 1];
    let Op::Binary(op, rhs) = node.op else {
        unreachable!()
    };
    let a = node.source;
    if matches!(node.ty, Ty::Real | Ty::Reals) {
        let sign = match op {
            Binary::Add => '+',
            Binary::Sub => '-',
            Binary::Mul => '*',
            Binary::Div => '/',
        };
        return format!("finite(v{a} as f64 {sign} v{rhs} as f64)?");
    }
    let method = match op {
        Binary::Add => "add",
        Binary::Sub => "sub",
        Binary::Mul => "mul",
        Binary::Div => unreachable!(),
    };
    if bounded {
        format!("v{a}.wrapping_{method}(v{rhs})")
    } else {
        format!("v{a}.checked_{method}(v{rhs})?")
    }
}

fn lane(g: &Graph, id: usize, seen: &mut [bool], bounded: bool) {
    if seen[id] || !matches!(g.ty(id), Ty::Vector | Ty::Reals) {
        return;
    }
    seen[id] = true;
    if id == 0 {
        println!("let v0 = x as i64;");
        return;
    }
    let node = &g.nodes[id - 1];
    let Op::Binary(_, rhs) = node.op else {
        unreachable!()
    };
    lane(g, node.source, seen, bounded);
    lane(g, rhs, seen, bounded);
    println!("let v{id} = {};", expression(g, id, bounded));
}

fn emit(name: &str, src: &str, input: &str, bounded: bool) {
    lower(name, src, input, bounded, false);
}

fn lower(name: &str, src: &str, input: &str, bounded: bool, fuse: bool) {
    let g = parse(src).unwrap();
    assert!(g.contracts.is_empty() && g.helper_contracts.is_empty());
    let mut types = String::new();
    let mut values = String::new();
    for (_, id) in &g.outputs {
        types.push_str(match g.ty(*id) {
            Ty::Int => "i64,",
            Ty::Real => "f64,",
            _ => panic!("scalar outputs only"),
        });
        values.push_str(&format!("v{id},"));
    }
    if input == "widened" {
        println!(
            "#[inline(never)] fn {name}(producer: &buffers::Widened) -> Option<({types})> {{ let xs=producer.values();"
        );
    } else {
        println!("#[inline(never)] fn {name}(xs: &[{input}]) -> Option<({types})> {{");
    }
    // Absolute bounds on every integer lane and every partial sum. A failed
    // guard requests replay, including when the bound is too conservative.
    if bounded {
        match input {
            "i16" | "widened" => println!("let b0 = 32768u128;"),
            "i64" => {
                println!("let b0 = xs.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0) as u128;")
            }
            _ => unreachable!(),
        }
    }
    let mut sums = Vec::new();
    for (i, node) in g.nodes.iter().enumerate() {
        let id = i + 1;
        let a = node.source;
        if bounded {
            assert!(matches!(node.ty, Ty::Int | Ty::Vector));
            let bound = match node.op {
                Op::Length => "xs.len() as u128".into(),
                Op::Sum => format!("b{a} * xs.len() as u128"),
                Op::Binary(Binary::Mul, r) => format!("b{a} * b{r}"),
                Op::Binary(Binary::Add | Binary::Sub, r) => format!("b{a} + b{r}"),
                _ => panic!("unsupported bound"),
            };
            println!("let b{id} = {bound}; if b{id} > i64::MAX as u128 {{ return None; }}");
        }
        if fuse {
            // One stage only: reductions may not feed any map in this group.
            assert!(bounded);
            match node.op {
                Op::Binary(_, r) if g.ty(a) == Ty::Vector && g.ty(r) == Ty::Vector => (),
                Op::Sum => sums.push((id, a)),
                _ => panic!("expected independent integer reductions"),
            }
            continue;
        }
        match node.op {
            Op::Length => println!("let v{id} = xs.len() as i64;"),
            Op::Sum => {
                let (init, step) = match node.ty {
                    Ty::Real => ("-0.0f64", format!("s + v{a}")),
                    Ty::Int if bounded => ("0i64", format!("s.wrapping_add(v{a})")),
                    Ty::Int => ("0i64", format!("s.checked_add(v{a})?")),
                    _ => unreachable!(),
                };
                println!("let v{id} = {{ let mut s = {init}; for &x in xs {{");
                lane(&g, a, &mut vec![false; id], bounded);
                println!("s = {step}; }} s }};");
                if node.ty == Ty::Real {
                    println!("finite(v{id})?;");
                }
            }
            Op::Binary(..) if matches!(node.ty, Ty::Vector | Ty::Reals) => (),
            Op::Binary(..) => println!("let v{id} = {};", expression(&g, id, bounded)),
            _ => panic!("unsupported operation"),
        }
    }
    if fuse {
        for (id, _) in &sums {
            println!("let mut v{id}=0i64;");
        }
        println!("for &x in xs {{");
        let mut seen = vec![false; g.nodes.len() + 1];
        for (id, a) in sums {
            lane(&g, a, &mut seen, true);
            println!("v{id}=v{id}.wrapping_add(v{a});");
        }
        println!("}}");
    }
    // Length-only and dead maps can fail in the eager interpreter.
    let mut consumed = vec![false; g.nodes.len() + 1];
    for (i, node) in g.nodes.iter().enumerate().rev() {
        if matches!(node.ty, Ty::Vector | Ty::Reals) {
            assert!(consumed[i + 1], "unobserved map");
        }
        if !matches!(node.op, Op::Length) {
            consumed[node.source] = true;
        }
        if let Op::Binary(_, rhs) = node.op {
            consumed[rhs] = true;
        }
    }
    println!("Some(({values})) }}");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("held") {
        let p = composite::Program::parse(include_str!("../examples/peaks.tes")).unwrap();
        print!("{}", p.rust().unwrap());
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("analyze") {
        let program = composite::Program::parse(include_str!("../examples/analyze.tes")).unwrap();
        print!("{}", program.rust().unwrap());
        return;
    }
    emit("pair_checked", PAIR, "i64", false);
    emit("pair_split", PAIR, "i16", true);
    lower("pair_fused", PAIR, "i16", true, true);
    lower("pair_scan", PAIR, "i64", true, true);
    lower("pair_known", PAIR, "widened", true, true);
    emit("stats", STATS, "i64", false);
    emit("energy", ENERGY, "i64", false);
    emit("other", OTHER, "i64", false);
    for (name, src) in [("energy", ENERGY), ("other", OTHER)] {
        emit(&format!("{name}_guard"), src, "i64", true);
        emit(&format!("{name}_small"), src, "i16", true);
    }
}
