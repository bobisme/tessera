use std::fmt::Write;
use tessera::composite::trial::*;
fn ty(t: Ty) -> &'static str {
    match t {
        Ty::I => "i64",
        Ty::F => "double",
        Ty::Bool => "i1",
    }
}
fn args(edge: &Edge) -> String {
    format!("label %b{}", edge.0)
}
pub fn emit(ir: &Ir) -> String {
    let mut out = String::new();
    for m in ["add", "sub", "mul"] {
        writeln!(
            out,
            "declare {{i64,i1}} @llvm.s{m}.with.overflow.i64(i64,i64)"
        )
        .unwrap();
    }
    out.push_str("define i64 @kernel(i64 %v0,i64 %v1,i64 %v2) {\n");
    let mut incoming = vec![vec![]; ir.blocks.len()];
    for (from, b) in ir.blocks.iter().enumerate() {
        match b.end.as_ref().unwrap() {
            End::Jump(a) => incoming[a.0].push((from, a)),
            End::Branch(_, a, c) => {
                incoming[a.0].push((from, a));
                incoming[c.0].push((from, c));
            }
            End::Return(_) => (),
        }
    }
    for (bid, b) in ir.blocks.iter().enumerate() {
        writeln!(out, "b{bid}:").unwrap();
        if bid != 0 {
            for (index, V(id, t)) in b.args.iter().enumerate() {
                let vals = incoming[bid]
                    .iter()
                    .map(|(from, e)| format!("[ %v{}, %b{from} ]", e.1[index].0))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(out, "  %v{id} = phi {} {vals}", ty(*t)).unwrap();
            }
        }
        for (i, &(V(id, t), op)) in b.ops.iter().enumerate() {
            let kind = ty(t);
            let rhs = match op {
                Op::Int(x) => format!("add i64 0, {x}"),
                Op::Real(x) => format!("bitcast i64 {} to double", x.to_bits()),
                Op::Math(m, V(a, _), V(c, _)) => {
                    let op = match m {
                        Math::Add => "add",
                        Math::Sub => "sub",
                        Math::Mul => "mul",
                    };
                    if t == Ty::F {
                        format!("f{op} double %v{a}, %v{c}")
                    } else if matches!(b.ops.get(i + 1), Some((_, Op::Overflow(_)))) {
                        writeln!(out,"  %pair{id} = call {{i64,i1}} @llvm.s{op}.with.overflow.i64(i64 %v{a},i64 %v{c})").unwrap();
                        format!("extractvalue {{i64,i1}} %pair{id}, 0")
                    } else {
                        format!("{op} i64 %v{a}, %v{c}")
                    }
                }
                Op::Overflow(V(x, _)) => format!("extractvalue {{i64,i1}} %pair{x}, 1"),
                Op::NonFinite(V(x, _)) => {
                    writeln!(out,"  %bits{id} = bitcast double %v{x} to i64\n  %exp{id} = and i64 %bits{id}, 9218868437227405312").unwrap();
                    format!("icmp eq i64 %exp{id}, 9218868437227405312")
                }
                Op::Compare(c, V(a, _), V(d, _)) => {
                    let pred = match c {
                        Cmp::Eq => "eq",
                        Cmp::Ne => "ne",
                        Cmp::Lt => "slt",
                        Cmp::Le => "sle",
                        Cmp::Gt => "sgt",
                        Cmp::Ge => "sge",
                    };
                    format!("icmp {pred} i64 %v{a}, %v{d}")
                }
                Op::Select(V(c, _), V(x, _), V(y, _)) => {
                    format!("select i1 %v{c}, {kind} %v{x}, {kind} %v{y}")
                }
                Op::Load(V(p, _), V(k, _)) | Op::Store(V(p, _), V(k, _), _) => {
                    writeln!(out,"  %p{id} = inttoptr i64 %v{p} to ptr\n  %addr{id} = getelementptr i64, ptr %p{id}, i64 %v{k}").unwrap();
                    if let Op::Store(_, _, V(x, xt)) = op {
                        writeln!(out, "  store {} %v{x}, ptr %addr{id}, align 8", ty(xt)).unwrap();
                        continue;
                    }
                    format!("load {kind}, ptr %addr{id}, align 8")
                }
                Op::RuneCount(V(f, _), V(p, _)) => {
                    writeln!(out, "  %f{id} = inttoptr i64 %v{f} to ptr").unwrap();
                    format!("call i64 %f{id}(i64 %v{p})")
                }
            };
            writeln!(out, "  %v{id} = {rhs}").unwrap();
        }
        let term = match b.end.as_ref().unwrap() {
            End::Jump(a) => format!("br {}", args(a)),
            End::Branch(V(x, _), a, c) => format!("br i1 %v{x}, {}, {}", args(a), args(c)),
            End::Return(V(x, _)) => format!("ret i64 %v{x}"),
        };
        writeln!(out, "  {term}").unwrap();
    }
    out.push_str("}\n");
    out
}
