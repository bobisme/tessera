//! Dense reverse mode. One launch per matrix product or contiguous group
//! of equal-shape maps. Each thread owns one destination, including in AD.
use super::*;

#[derive(Default)]
pub(super) struct Schedule {
    pub targets: Vec<(String, usize)>,
    pub shapes: Vec<Shape>,
    pub passes: Vec<(String, usize)>,
}

// Device table per slot: primal address, adjoint address, rows, columns.
fn address(id: usize, adj: bool) -> usize {
    32 * id + 8 * usize::from(adj)
}
fn read(code: &mut String, id: usize, adj: bool, reg: &str) {
    writeln!(code, " ld.global.u64 x,[info+{}];", address(id, adj)).unwrap();
    load(code, "f64", 8, reg, "i");
}
fn write(code: &mut String, id: usize, adj: bool, reg: &str) {
    check(code, "f64", reg);
    writeln!(code, " ld.global.u64 x,[info+{}];", address(id, adj)).unwrap();
    store(code, "f64", 8, reg, "x", "i");
}
fn accumulate(code: &mut String, id: usize) {
    read(code, id, true, "acc");
    code.push_str(" add.rn.f64 acc,acc,tmp;\n");
    write(code, id, true, "acc");
}

// C = A B; dA += dC Bᵀ; dB += Aᵀ dC. Transposition changes
// just the start and increment of each reader, with no temporary copy.
enum Product {
    Forward,
    Left,
    Right,
}
fn product(code: &mut String, a: usize, b: usize, c: usize, op: Product) {
    let (lhs, rhs, dst, inner) = match op {
        Product::Forward => (address(a, false), address(b, false), c, 32 * a + 24),
        Product::Left => (address(c, true), address(b, false), a, 32 * b + 24),
        Product::Right => (address(a, false), address(c, true), b, 32 * a + 16),
    };
    writeln!(
        code,
        " ld.global.u64 x,[info+{lhs}];
 ld.global.u64 z,[info+{rhs}];
 ld.global.u32 width,[info+{}];
 ld.global.u32 k,[info+{inner}];
 div.u32 row,i,width;
 rem.u32 col,i,width;",
        32 * dst + 24
    )
    .unwrap();
    if matches!(op, Product::Right) {
        writeln!(
            code,
            " mov.u32 a,row;\n ld.global.u32 t,[info+{}];",
            32 * a + 24
        )
        .unwrap();
    } else {
        code.push_str(" mul.lo.u32 a,row,k;\n mov.u32 t,1;\n");
    }
    if matches!(op, Product::Left) {
        code.push_str(" mul.lo.u32 b,col,k;\n mov.u32 h,1;\n");
    } else {
        code.push_str(" mov.u32 b,col;\n mov.u32 h,width;\n");
    }
    code.push_str(
        " mov.f64 tmp,0d0000000000000000;
 mov.u32 j,0;
DOT:
 setp.ge.u32 p,j,k;
 @p bra DONE;
 mul.wide.u32 ptr,a,8;
 add.u64 ptr,x,ptr;
 ld.global.f64 v0,[ptr];
 mul.wide.u32 ptr,b,8;
 add.u64 ptr,z,ptr;
 ld.global.f64 v1,[ptr];
 mul.rn.f64 val,v0,v1;
 add.rn.f64 tmp,tmp,val;
 add.u32 a,a,t;
 add.u32 b,b,h;
 add.u32 j,j,1;
 bra DOT;
DONE:\n",
    );
    if matches!(op, Product::Forward) {
        write(code, dst, false, "tmp")
    } else {
        accumulate(code, dst)
    }
}

fn operand(p: &Plan, code: &mut String, id: usize, reg: &str, local: usize) {
    if id >= local && !matches!(p.steps[id - 1].op, Literal(_)) {
        writeln!(code, " mov.f64 {reg},v{};", id + 2).unwrap();
        return;
    }
    if id > 0
        && let Literal(x) = p.steps[id - 1].op
    {
        writeln!(code, " mov.f64 {reg},{};", number(x, false)).unwrap();
    } else {
        read(code, id, false, reg)
    }
}

fn map(p: &Plan, code: &mut String, id: usize, local: Option<usize>, active: &[bool]) {
    let s = &p.steps[id - 1];
    let a = s.src;
    let start = local.unwrap_or(usize::MAX);
    operand(p, code, a, "v0", start);
    if let Binary(_, b) = s.op {
        operand(p, code, b, "v1", start)
    }
    if local.is_some() {
        let inst = match s.op {
            Binary("+", _) => "add.rn.f64 val,v0,v1",
            Binary("-", _) => "sub.rn.f64 val,v0,v1",
            Binary("*", _) => "mul.rn.f64 val,v0,v1",
            Binary("/", _) => "div.rn.f64 val,v0,v1",
            Unary("abs") => "abs.f64 val,v0",
            Unary("sqrt") => "sqrt.rn.f64 val,v0",
            _ => unreachable!(),
        };
        writeln!(code, " {inst};").unwrap();
        // Keep internal edges in registers; save primals for the reverse pass.
        writeln!(code, " mov.f64 v{},val;", id + 2).unwrap();
        write(code, id, false, "val");
        return;
    }
    read(code, id, true, "g0");
    match s.op {
        Binary(op, b) => {
            for (right, dst) in [(false, a), (true, b)] {
                if !active[dst] {
                    continue;
                }
                match (op, right) {
                    ("*", false) => code.push_str(" mul.rn.f64 tmp,g0,v1;\n"),
                    ("*", true) => code.push_str(" mul.rn.f64 tmp,g0,v0;\n"),
                    ("-", true) => code.push_str(" neg.f64 tmp,g0;\n"),
                    ("/", false) => code.push_str(" div.rn.f64 tmp,g0,v1;\n"),
                    ("/", true) => {
                        read(code, id, false, "val");
                        code.push_str(
                            " neg.f64 tmp,g0;\n mul.rn.f64 tmp,tmp,val;\n div.rn.f64 tmp,tmp,v1;\n",
                        );
                    }
                    _ => code.push_str(" mov.f64 tmp,g0;\n"),
                }
                accumulate(code, dst);
            }
        }
        Unary(op) => {
            code.push_str(
                " setp.eq.f64 p,v0,0d0000000000000000;\n @p atom.global.or.b32 u,[flag],2;\n",
            );
            if op == "sqrt" {
                read(code, id, false, "val");
                code.push_str(" add.rn.f64 tmp,val,val;\n div.rn.f64 tmp,g0,tmp;\n");
            } else {
                code.push_str(" setp.lt.f64 p,v0,0d0000000000000000;\n neg.f64 tmp,g0;\n @!p mov.f64 tmp,g0;\n");
            }
            accumulate(code, a);
        }
        _ => unreachable!(),
    }
}

pub(super) fn compile(p: &Plan, tree: bool) -> ResultOf<Kernel> {
    let err = "GPU training requires distinct gradients of one final sum";
    let mut schedule = Schedule::default();
    let mut loss = None;
    for (field, id) in &p.outputs {
        let Some(Step {
            op: Grad(l), src, ..
        }) = id.checked_sub(1).and_then(|j| p.steps.get(j))
        else {
            return Err(err.into());
        };
        if loss.replace(*l).is_some_and(|old| old != *l)
            || schedule.targets.iter().any(|t| t.1 == *src)
        {
            return Err(err.into());
        }
        schedule.targets.push((field.clone(), *src));
    }
    let loss = loss.ok_or(err)?;
    if loss == 0
        || !matches!(p.steps[loss - 1].op, Sum)
        || p.steps[loss..]
            .iter()
            .any(|s| !matches!(s.op,Grad(l) if l==loss))
    {
        return Err(err.into());
    }
    let seed = p.steps[loss - 1].src;
    let shape = p.slots[seed].clone();
    if shape.is_empty() {
        return Err(err.into());
    }
    schedule.shapes = p.slots[..loss].to_vec();
    let mut active = vec![false; loss];
    for &(_, id) in &schedule.targets {
        active[id] = true
    }
    let mut groups: Vec<Vec<usize>> = vec![];
    for id in p.inputs.len()..loss {
        let s = &p.steps[id - 1];
        let domain = &p.slots[id];
        match s.op {
            Literal(_) => continue,
            Matmul(_) if domain.len() == 2 => {}
            Unary("abs" | "sqrt") | Binary("+" | "-" | "*" | "/", _) if !domain.is_empty() => {
                for arg in s.rule().sources(s.src).into_iter().flatten() {
                    if p.slots[arg] != *domain
                        && !(arg > 0 && matches!(p.steps[arg - 1].op, Literal(_)))
                    {
                        return Err(unsupported(s.line));
                    }
                }
            }
            _ => return Err(unsupported(s.line)),
        }
        active[id] = s
            .rule()
            .sources(s.src)
            .into_iter()
            .flatten()
            .any(|j| active[j]);
        if !matches!(s.op, Matmul(_))
            && let Some(last) = groups.last_mut()
            && !matches!(p.steps[last[0] - 1].op, Matmul(_))
            && p.slots[last[0]] == *domain
        {
            last.push(id);
        } else {
            groups.push(vec![id])
        }
    }
    let mut needed = vec![false; loss];
    needed[seed] = active[seed];
    for id in (p.inputs.len()..loss).rev() {
        if needed[id] {
            let s = &p.steps[id - 1];
            for j in s.rule().sources(s.src).into_iter().flatten() {
                needed[j] = active[j]
            }
        }
    }
    let mut code = String::from(".version 7.0\n.target sm_70\n.address_size 64\n");
    let mut pass = |name: String, domain: usize, body: &mut dyn FnMut(&mut String)| {
        code += &entry(&name, "f64", loss + 2);
        code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n");
        body(&mut code);
        code.push_str(" ret;\n}\n");
        schedule.passes.push((name, domain));
    };
    for group in &groups {
        let id = group[0];
        let s = &p.steps[id - 1];
        if let Matmul(b) = s.op {
            pass(format!("product_{id}"), id, &mut |c| {
                product(c, s.src, b, id, Product::Forward)
            });
        } else {
            pass(format!("map_{id}"), id, &mut |c| {
                for &j in group {
                    map(p, c, j, Some(id), &active)
                }
            });
        }
    }
    pass("seed".into(), seed, &mut |c| {
        c.push_str(" mov.f64 val,0d3FF0000000000000;\n");
        write(c, seed, true, "val");
    });
    for group in groups.iter().rev() {
        let id = group[0];
        let s = &p.steps[id - 1];
        if let Matmul(b) = s.op {
            if needed[id] && active[s.src] {
                pass(format!("left_{id}"), s.src, &mut |c| {
                    product(c, s.src, b, id, Product::Left)
                })
            }
            if needed[id] && active[b] {
                pass(format!("right_{id}"), b, &mut |c| {
                    product(c, s.src, b, id, Product::Right)
                })
            }
        } else if group.iter().any(|&j| needed[j]) {
            pass(format!("back_{id}"), id, &mut |c| {
                for &j in group.iter().rev() {
                    if needed[j] {
                        map(p, c, j, None, &active)
                    }
                }
            });
        }
    }
    code += &entry("evaluate", "f64", 2);
    if tree {
        code.push_str(" mov.f64 val,0d0000000000000000;\n setp.ge.u32 p,i,n;\n @p bra PAD;\n")
    } else {
        code.push_str(" setp.ge.u32 p,i,n;\n @p ret;\n")
    }
    read(&mut code, seed, false, "val");
    if tree {
        reduce(&mut code, "f64", 8)
    } else {
        store(&mut code, "f64", 8, "val", "y", "i");
        code.push_str(" ret;\n}\n");
    }
    emit_fold(&mut code, "f64", 8, tree);
    emit_sgd(&mut code);
    Ok(Kernel {
        ptx: code,
        shape,
        sum: true,
        grad: true,
        collapse: false,
        matrix: false,
        network: Some(schedule),
    })
}
